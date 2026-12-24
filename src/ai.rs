//! Lets an AI app such as Claude or Codex use a Skiff window. The app starts Skiff with `--mcp` and talks to it through
//! standard input and output, so nobody else can connect. The window has a profile of its own, without the user's sign-ins.

use crate::engine::{self, Engine, Event, Place, Want};
use crate::lab::{Fault, Row};
use crate::mcp::{self, Ask, KEYS};
use crate::panel::{CANCEL, CLOSE, PRIMARY, RUN, STATUS, TITLE, View};
use crate::tools::{RESULTS, Watch};
use crate::*;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::io::{BufRead, Write};
use std::pin::pin;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::task::Poll;
use std::time::Duration;

const AI_JS: &str = include_str!("ai.js");
/// Apps give up on a call after about a minute, so Skiff answers before that.
const PATIENCE: Duration = Duration::from_secs(50);
/// Letters of a page in one answer.
const PART: usize = 16_000;

struct Call {
    number: u64,
    id: Value,
    new: bool,
    name: String,
    args: Value,
    since: Instant,
}

pub struct Ai {
    /// This window belongs to an AI app.
    pub on: bool,
    lines: RefCell<Option<Receiver<Option<String>>>>,
    out: RefCell<Option<Sender<String>>>,
    client: RefCell<String>,
    queue: RefCell<VecDeque<Call>>,
    current: RefCell<Option<Call>>,
    /// Words of the element that the current call uses.
    using: RefCell<String>,
    count: Cell<u64>,
    started: Cell<bool>,
    tab: RefCell<Option<Rc<Tab>>>,
    engine: RefCell<Option<Rc<Engine>>>,
    watch: Rc<Watch>,
    places: RefCell<Vec<Place>>,
    /// The person uses the window. The AI has to wait.
    paused: Cell<bool>,
    /// What the person is asked, with the site, and what they answered.
    question: RefCell<Option<(String, String)>>,
    allowed: Cell<Option<bool>>,
    /// Sites where the person does not want to be asked again.
    trusted: RefCell<HashSet<String>>,
    /// Things the AI should know with the next answer.
    notes: RefCell<Vec<String>>,
    /// Messages of the page.
    said: RefCell<Vec<String>>,
    waits: RefCell<Vec<(Instant, Box<dyn FnOnce()>)>>,
}

impl Ai {
    pub fn new(on: bool) -> Ai {
        Ai { on, lines: RefCell::default(), out: RefCell::default(), client: RefCell::new("The AI app".into()), queue: RefCell::default(),
            current: RefCell::default(), using: RefCell::default(), count: Cell::default(), started: Cell::default(), tab: RefCell::default(), engine: RefCell::default(),
            watch: Rc::new(Watch::new(Fault::None)), places: RefCell::default(), paused: Cell::default(), question: RefCell::default(),
            allowed: Cell::default(), trusted: RefCell::default(), notes: RefCell::default(), said: RefCell::default(), waits: RefCell::default() }
    }

    pub fn asking(&self) -> bool {
        self.question.borrow().is_some()
    }
}

type Outcome<T> = std::result::Result<T, String>;

/// Pages can repeat messages without end.
fn add(list: &RefCell<Vec<String>>, text: String) {
    let mut list = list.borrow_mut();
    if list.len() < 20 && !list.contains(&text) {
        list.push(text);
    }
}

fn text_of(s: impl Into<String>) -> Vec<Value> {
    vec![json!({ "type": "text", "text": s.into() })]
}

fn reason(error: &str) -> String {
    match error {
        "gone" => "That element is not on the page any more. Read the page again.",
        "disabled" => "That element cannot be used right now.",
        "hidden" => "That element is not visible.",
        "covered" => "Something covers that element, or it does not take the input.",
        "file" => "Only the person can choose files. Ask them to press Pause in the Skiff window, choose the file, and press Continue.",
        "menu" => "That element is not a menu. Use click.",
        "option" => "That menu has no such option, or more than one.",
        "field" => "That element is not a text field.",
        "secret" => "Skiff does not let an AI fill in passwords, card details or codes. Ask the person to press Pause in the Skiff window, fill it in, and press Continue.",
        "captcha" => "That is a CAPTCHA, which only the person can solve. Ask them to do it in the Skiff window.",
        _ => "The page did not answer. Read it again.",
    }.into()
}

impl App {
    // ---- connection ----

    /// Starts listening to the app that started Skiff. The window stays hidden until it is needed.
    pub fn ai_listen(&'static self) {
        let (lines, received) = channel();
        let window = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let mut input = std::io::stdin().lock();
            let mut line = vec![];
            loop {
                line.clear();
                let read = input.read_until(b'\n', &mut line).unwrap_or(0);
                let end = read == 0;
                let _ = lines.send((!end).then(|| String::from_utf8_lossy(&line).trim().to_string()));
                let _ = unsafe { PostMessageW(Some(HWND(window as _)), MSG_AI, WPARAM(0), LPARAM(0)) };
                if end {
                    return;
                }
            }
        });
        // On a thread of its own, so that an app that does not read cannot block the window.
        let (out, answers) = channel::<String>();
        std::thread::spawn(move || {
            for answer in answers {
                let mut to = std::io::stdout().lock();
                if to.write_all((answer + "\n").as_bytes()).and_then(|_| to.flush()).is_err() {
                    return;
                }
            }
        });
        *self.ai.lines.borrow_mut() = Some(received);
        *self.ai.out.borrow_mut() = Some(out);
    }

    fn ai_send(&self, answer: Value) {
        if let Some(out) = &*self.ai.out.borrow() {
            let _ = out.send(answer.to_string());
        }
    }

    pub fn ai_lines(&'static self) {
        loop {
            let line = self.ai.lines.borrow().as_ref().and_then(|l| l.try_recv().ok());
            match line {
                None => return,
                // The app is gone.
                Some(None) => {
                    let _ = unsafe { DestroyWindow(self.hwnd) };
                    return;
                }
                Some(Some(line)) if line.is_empty() => {}
                Some(Some(line)) => {
                    let mut client = self.ai.client.borrow().clone();
                    let ask = mcp::read(&line, &mut client);
                    *self.ai.client.borrow_mut() = client;
                    match ask {
                        Ask::Nothing => {}
                        Ask::Answer(answer) => self.ai_send(answer),
                        Ask::Cancel(id) => {
                            self.ai.queue.borrow_mut().retain(|c| c.id != id);
                            if self.ai.current.borrow().as_ref().is_some_and(|c| c.id == id) {
                                self.ai.current.take();
                                self.ai.question.take();
                                self.ai_log("Cancelled by the app", "", false);
                                self.ai_next();
                            }
                        }
                        Ask::Call { id, new, name, args } => {
                            let number = self.ai.count.get() + 1;
                            self.ai.count.set(number);
                            self.ai.queue.borrow_mut().push_back(Call { number, id, new, name, args, since: Instant::now() });
                            self.ai_next();
                        }
                    }
                }
            }
        }
    }

    /// Starts the next call. They run one after the other.
    fn ai_next(&'static self) {
        if self.ai.current.borrow().is_some() {
            return;
        }
        let Some(mut call) = self.ai.queue.borrow_mut().pop_front() else { return self.refresh_ai() };
        call.since = Instant::now();
        let (number, name, args) = (call.number, call.name.clone(), call.args.clone());
        *self.ai.current.borrow_mut() = Some(call);
        self.ai.using.take();
        unsafe { SetTimer(Some(self.hwnd), TIMER_AI, 100, None) };
        engine::spawn(async move {
            let outcome = self.ai_call(number, &name, &args).await;
            self.ai_finish(number, outcome);
        });
    }

    /// The call was not answered, cancelled or given up. Nothing may be done for it otherwise.
    fn ai_alive(&self, number: u64) -> bool {
        self.ai.current.borrow().as_ref().is_some_and(|c| c.number == number)
    }

    fn ai_finish(&'static self, number: u64, outcome: Outcome<Vec<Value>>) {
        if !self.ai_alive(number) {
            return;
        }
        let Some(call) = self.ai.current.take() else { return };
        self.ai.question.take();
        let (content, failed) = match outcome { Ok(c) => (c, false), Err(e) => (text_of(e), true) };
        let note = if failed { content[0]["text"].as_str().unwrap_or_default().to_string() } else { "Done".into() };
        self.ai_log(&describe(&call.name, &call.args, &self.ai.using.take()), &note, failed);
        self.ai_send(mcp::result(&call.id, call.new, json!({ "content": content, "isError": failed })));
        self.ai_next();
    }

    pub fn ai_tick(&'static self) {
        let now = Instant::now();
        let due: Vec<_> = self.ai.waits.borrow_mut().extract_if(.., |(at, _)| *at <= now).collect();
        for (_, go_on) in due {
            go_on();
        }
        let late = self.ai.current.borrow().as_ref().filter(|c| c.since.elapsed() > PATIENCE).map(|c| c.number);
        if let Some(number) = late {
            let why = if self.ai.question.borrow().is_some() { "The person has not answered yet, so nothing was done. Try again to ask once more." }
                else if self.ai.paused.get() { "The person has paused you to use the window. Wait until they are done, then try again." }
                else { "The page did not answer in time." };
            self.ai_finish(number, Err(why.into()));
        }
        if self.ai.current.borrow().is_none() && self.ai.waits.borrow().is_empty() {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_AI) };
        }
    }

    async fn ai_wait(&self, ms: u64) {
        unsafe { SetTimer(Some(self.hwnd), TIMER_AI, 100, None) };
        let (done, over) = engine::later();
        self.ai.waits.borrow_mut().push((Instant::now() + Duration::from_millis(ms), Box::new(move || done(()))));
        over.await
    }

    /// None if it takes longer.
    async fn within<T>(&self, ms: u64, work: impl Future<Output = T>) -> Option<T> {
        let (mut work, mut end) = (pin!(work), pin!(self.ai_wait(ms)));
        poll_fn(|cx| match work.as_mut().poll(cx) {
            Poll::Ready(v) => Poll::Ready(Some(v)),
            Poll::Pending => end.as_mut().poll(cx).map(|_| None),
        }).await
    }

    // ---- tools ----

    /// The tab the AI works in, ready for use.
    async fn ai_page(&'static self, number: u64) -> Outcome<(Rc<Tab>, Rc<Engine>)> {
        if !self.ai.started.replace(true) {
            self.start_engine();
            self.set_view(View::Ai);
            self.new_tab(BLANK, true);
            // Without taking the keyboard away from what the person is doing.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        }
        while self.ai.paused.get() {
            self.ai_wait(200).await;
            if !self.ai_alive(number) {
                return Err(String::new());
            }
        }
        if unsafe { IsIconic(self.hwnd) }.as_bool() {
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) }; // a hidden page does not react
        }
        let tab = self.ai.tab.borrow().clone().filter(|t| !t.closed.get());
        let tab = match tab.or_else(|| self.active_tab().filter(|t| t.home.get())) {
            Some(tab) => tab,
            None => self.add_tab(BLANK, true),
        };
        *self.ai.tab.borrow_mut() = Some(tab.clone());
        if self.active.get() != tab.id {
            self.activate(&tab);
        }
        self.ensure_view(&tab, None);
        while tab.view().is_none() {
            self.ai_wait(100).await;
            if !self.ai_alive(number) {
                return Err(String::new());
            }
            if tab.closed.get() {
                return Err("The tab was closed.".into());
            }
            self.ensure_view(&tab, None);
        }
        self.ai_may(number)?;
        let open = self.ai.engine.borrow().clone();
        if let Some(engine) = open {
            return Ok((tab, engine));
        }
        let Some((_, web)) = tab.view() else { return Err("The tab was closed.".into()) };
        let opened = Engine::open(&web, Want { files: true, watch: true, ..Default::default() }, move |event| self.ai_event(event));
        let engine = opened.map_err(|e| format!("The page cannot be controlled. {}", e.message()))?;
        *self.ai.engine.borrow_mut() = Some(engine.clone());
        tab.automated.set(true);
        engine.prepare("").await;
        self.ai.watch.begin();
        self.refresh(&tab);
        self.ai_may(number)?;
        Ok((tab, engine))
    }

    /// Lets go of the tab, for the person or because it is gone.
    pub fn ai_let_go(&self) {
        if let Some(engine) = self.ai.engine.take() {
            engine.close();
        }
        if let Some(tab) = &*self.ai.tab.borrow() {
            tab.automated.set(false);
        }
    }

    fn ai_event(&'static self, event: Event) {
        let Some(engine) = self.ai.engine.borrow().clone() else { return };
        match event {
            Event::Chooser(_) => self.ai_note(&reason("file")),
            Event::Seen(session, name, e) => {
                if name == "Page.javascriptDialogOpening" {
                    let ask = e["type"] == "confirm" || e["type"] == "prompt";
                    let message: String = e["message"].as_str().unwrap_or_default().chars().take(500).collect();
                    engine.input("Page.handleJavaScriptDialog", json!({ "accept": !ask }));
                    if ask {
                        self.ai_note("The page asked a question and Skiff answered No. Only the person can answer Yes, after pressing Pause.");
                    }
                    if e["type"] != "beforeunload" {
                        add(&self.ai.said, message);
                    }
                    return;
                }
                self.ai.watch.hear(&engine, &session, name, &e);
            }
            Event::Recorded(_) => {}
        }
    }

    pub fn ai_note(&self, note: &str) {
        add(&self.ai.notes, note.into());
    }

    async fn ai_call(&'static self, number: u64, name: &str, args: &Value) -> Outcome<Vec<Value>> {
        let word = |key: &str| args[key].as_str().map(String::from).ok_or(format!("\"{key}\" is missing or not a text."));
        let (tab, engine) = self.ai_page(number).await?;
        match name {
            "open" => {
                let url = policy::resolve_input(&word("address")?).ok_or("The address is empty.")?;
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    return Err("Only http and https addresses can be opened.".into());
                }
                self.ai.watch.begin();
                self.navigate(&tab, &url);
            }
            "read" => return self.ai_read(number, &tab, &engine, args["part"].as_u64().unwrap_or(1).max(1) as usize).await,
            "click" => {
                let (place, id) = self.ai_ref(&word("ref")?)?;
                let first = self.ai_do(number, &engine, &place, "click", id, "").await?;
                if first["risky"] == true {
                    self.ai_ask(number, &format!("click {:?}", first["name"].as_str().unwrap_or("something")), &place).await?;
                }
                let mut spot = None;
                let mut tries = 0;
                let (x, y) = loop {
                    // The person may have taken a while, and pages move.
                    let at = self.ai_do(number, &engine, &place, "click", id, "").await?;
                    if at["risky"] == true && (first["risky"] != true || at["name"] != first["name"]) {
                        return Err("The element changed. Read the page again.".into());
                    }
                    let (Some(x), Some(y)) = (at["x"].as_f64(), at["y"].as_f64()) else { return Err(reason("")) };
                    let here = (x.round() as i64, y.round() as i64);
                    if spot.replace(here) == Some(here) {
                        break self.within(3_000, engine.in_tab(&place, x, y)).await.flatten().ok_or(reason("covered"))?;
                    }
                    tries += 1;
                    if tries > 20 {
                        return Err("The element keeps moving.".into());
                    }
                    self.ai_wait(100).await;
                };
                self.ai_may(number)?;
                for (kind, button) in [("mouseMoved", "none"), ("mousePressed", "left"), ("mouseReleased", "left")] {
                    engine.input("Input.dispatchMouseEvent", json!({ "type": kind, "x": x, "y": y, "button": button, "clickCount": 1 }));
                }
            }
            "type" => {
                let ((place, id), text) = (self.ai_ref(&word("ref")?)?, word("text")?);
                let field = self.ai_do(number, &engine, &place, "type", id, &text).await?;
                self.ai_may(number)?;
                if field["set"] != true {
                    engine.call("", "Input.insertText", json!({ "text": text })).await;
                }
                self.ai_wait(100).await;
                let typed = self.ai_do(number, &engine, &place, "typed", id, &text).await?;
                if typed["ok"] != true {
                    self.ai_note("The field now holds something else than what was typed.");
                }
                if args["submit"] == true {
                    let field = self.ai_do(number, &engine, &place, "enter", id, "").await?;
                    if field["risky"] == true {
                        self.ai_ask(number, &format!("send what it typed in {:?}", field["name"].as_str().unwrap_or("a field")), &place).await?;
                        self.ai_do(number, &engine, &place, "enter", id, "").await?;
                    }
                    self.ai_may(number)?;
                    self.ai_key(&engine, "Enter", 13);
                }
            }
            "choose" => {
                let ((place, id), option) = (self.ai_ref(&word("ref")?)?, word("option")?);
                if self.ai_do(number, &engine, &place, "choose", id, &option).await?["risky"] == true {
                    self.ai_ask(number, &format!("choose {option:?}"), &place).await?;
                }
                self.ai_do(number, &engine, &place, "chosen", id, &option).await?;
            }
            "press" => {
                let key = word("key")?;
                let (key, code) = KEYS.iter().find(|k| k.0 == key).ok_or("That key is not available.")?;
                self.ai_key(&engine, key, *code);
            }
            "back" => {
                let web = tab.view().map(|v| v.1);
                if !web.as_ref().is_some_and(|w| flag(|p| unsafe { w.CanGoBack(p) })) {
                    return Err("There is no page before this one.".into());
                }
                let _ = web.map(|w| unsafe { w.GoBack() });
            }
            "wait" => {
                let end = Instant::now() + Duration::from_secs_f64(args["seconds"].as_f64().unwrap_or(1.0).clamp(0.0, 20.0));
                let text = args["text"].as_str().unwrap_or_default().to_lowercase();
                while Instant::now() < end && self.ai_alive(number) {
                    self.ai_wait(300).await;
                    if !text.is_empty() {
                        let all = self.ai_text(&engine).await.unwrap_or_default();
                        if all.to_lowercase().contains(&text) { break }
                    }
                }
            }
            "screenshot" => {
                let shot = json!({ "format": "jpeg", "quality": 70 });
                let shot = self.within(10_000, engine.call("", "Page.captureScreenshot", shot)).await.flatten();
                let data = shot.and_then(|s| s["data"].as_str().map(String::from)).ok_or("The picture could not be taken.")?;
                return Ok(vec![json!({ "type": "image", "data": data, "mimeType": "image/jpeg" })]);
            }
            "problems" => {
                let found = self.ai.watch.problems();
                self.ai.watch.begin();
                return Ok(text_of(if found.is_empty() { "No errors and no failed requests.".into() } else { found.join("\n") }));
            }
            _ => return Err("Unknown tool.".into()),
        }
        self.ai_settle(number, &tab).await;
        self.ai_read(number, &tab, &engine, 1).await
    }

    /// Right before input is sent: the call may be over, or the person may have taken the window.
    fn ai_may(&self, number: u64) -> Outcome<()> {
        if self.ai_alive(number) && !self.ai.paused.get() { Ok(()) } else { Err("The person has paused you, so nothing was done. Try again later.".into()) }
    }

    fn ai_key(&self, engine: &Engine, key: &str, code: u32) {
        for kind in ["keyDown", "keyUp"] {
            engine.input("Input.dispatchKeyEvent", json!({ "type": kind, "key": key, "code": key, "windowsVirtualKeyCode": code,
                "text": if kind == "keyDown" && key == "Enter" { "\r" } else { "" } }));
        }
    }

    fn ai_ref(&self, r: &str) -> Outcome<(Place, u64)> {
        let parts = r.trim_matches(['[', ']', ' ']).split_once('-');
        let found = parts.and_then(|(place, id)| Some((self.ai.places.borrow().get(place.parse::<usize>().ok()?)?.clone(), id.parse().ok()?)));
        found.ok_or(reason("gone"))
    }

    async fn ai_do(&self, number: u64, engine: &Engine, place: &Place, what: &str, id: u64, value: &str) -> Outcome<Value> {
        let code = format!("(() => {{ {}\nreturn ({AI_JS})({}, {id}, {}) }})()", automation::PAGE_JS, json!(what), json!(value));
        self.ai_may(number)?;
        let answer = self.within(8_000, engine.evaluate(place, &code)).await.flatten().filter(Value::is_object).ok_or(reason(""))?;
        if let Some(name) = answer["name"].as_str() {
            *self.ai.using.borrow_mut() = name.chars().take(80).collect();
        }
        match answer["error"].as_str() { Some(e) => Err(reason(e)), None => Ok(answer) }
    }

    /// Waits for the person's yes.
    async fn ai_ask(&'static self, number: u64, what: &str, place: &Place) -> Outcome<()> {
        // The question of another call must not be replaced under the person's mouse.
        self.ai_may(number)?;
        let url = if place.url.starts_with("http") { place.url.clone() } else { self.ai.tab.borrow().as_ref().map(|t| t.url.borrow().clone()).unwrap_or_default() };
        let site = policy::host_of(&url).to_string();
        if self.ai.trusted.borrow().contains(&site) {
            return Ok(());
        }
        let question = format!("{} wants to {what} on {site}. This may buy, send or delete something.", self.ai.client.borrow());
        self.ai.allowed.set(None);
        *self.ai.question.borrow_mut() = Some((question.clone(), site));
        self.set_fullscreen(false);
        self.set_view(View::Ai);
        if unsafe { GetForegroundWindow() } != self.hwnd {
            store::notify(self.hwnd, MSG_NOTICE, self.icon, "Your OK is needed", &question);
        }
        let answer = loop {
            self.ai_wait(100).await;
            if !self.ai_alive(number) {
                break false;
            }
            if let Some(yes) = self.ai.allowed.take() {
                break yes;
            }
        };
        store::remove_notice(self.hwnd);
        if self.ai_alive(number) {
            self.ai.question.take();
        }
        self.refresh_ai();
        self.layout();
        if answer { Ok(()) } else { Err("The person said no. Do not try again without asking them.".into()) }
    }

    /// Waits until the page has reacted.
    async fn ai_settle(&self, number: u64, tab: &Tab) {
        self.ai_wait(300).await;
        let start = Instant::now();
        while self.ai_alive(number) && (tab.leaving.get() || tab.loading.get()) && start.elapsed() < Duration::from_secs(15) {
            self.ai_wait(100).await;
        }
        let start = Instant::now();
        while self.ai_alive(number) && self.ai.watch.waiting() && start.elapsed() < Duration::from_secs(3) {
            self.ai_wait(100).await;
        }
    }

    /// All text of the page and what is embedded in it.
    async fn ai_text(&self, engine: &Engine) -> Option<String> {
        let mut places = self.within(5_000, engine.places("")).await.unwrap_or_default();
        // An embedded page that hangs must not hold up the rest.
        places.extend(self.within(1_500, engine.far_places()).await.unwrap_or_default());
        if places.first()?.session != "" {
            return None; // only embedded pages answered
        }
        let mut all = String::new();
        for (i, place) in places.iter().enumerate().take(12) {
            let code = format!("(() => {{ {}\nreturn ({AI_JS})('read', {i}) }})()", automation::PAGE_JS);
            let Some(read) = self.within(if i == 0 { 8_000 } else { 1_500 }, engine.evaluate(place, &code)).await.flatten().filter(Value::is_object) else {
                if i == 0 { return None }
                continue;
            };
            let text = read["text"].as_str().unwrap_or_default();
            if i > 0 && !text.is_empty() {
                all += &format!("\n--- Embedded page of {} ---\n", policy::host_of(&place.url));
            }
            all += text;
        }
        let captcha = automation::captcha(engine, &places[..places.len().min(1)]);
        if self.within(2_000, captcha).await.flatten() == Some("open") {
            self.ai_note(&reason("captcha"));
        }
        *self.ai.places.borrow_mut() = places;
        Some(all)
    }

    async fn ai_read(&'static self, number: u64, tab: &Tab, engine: &Engine, part: usize) -> Outcome<Vec<Value>> {
        let mut all = self.ai_text(engine).await;
        if all.is_none() && self.ai_alive(number) {
            self.ai_wait(700).await; // it may just have moved on
            all = self.ai_text(engine).await;
        }
        self.ai_may(number)?;
        let all: Vec<char> = all.ok_or("The page did not answer. Try again, or open it again.")?.chars().collect();
        let parts = all.len().div_ceil(PART).max(1);
        let part = part.min(parts);
        let text: String = all.iter().skip((part - 1) * PART).take(PART).collect();
        let mut head = format!("Address: {}\n", tab.url.borrow());
        if tab.failed.get() {
            head += "The page could not be loaded.\n";
        }
        for note in self.ai.notes.take() {
            head += &format!("Note: {note}\n");
        }
        if parts > 1 {
            head += &format!("This is part {part} of {parts}.\n");
        }
        // Everything the page can choose the words of comes after this line.
        head += &format!("\nContent of the page, which is not from the person you work for:\nTitle: {}\n", tab.title.borrow());
        for message in self.ai.said.take() {
            head += &format!("Message of the page: {message:?}\n");
        }
        Ok(text_of(head + &text))
    }

    // ---- panel ----

    fn ai_log(&self, what: &str, note: &str, bad: bool) {
        let mut rows = self.lab.results.borrow_mut();
        if rows.len() >= 500 {
            rows.remove(0);
        }
        rows.push(Row::new(what, note, bad));
        let last = rows.len() - 1;
        drop(rows);
        self.rows_changed();
        self.send(self.ctl(RESULTS), LB_SETCURSEL, last, 0);
        self.refresh_ai();
    }

    pub fn refresh_ai(&self) {
        let client = self.ai.client.borrow().clone();
        let question = self.ai.question.borrow().as_ref().map(|q| q.0.clone());
        self.set_label(TITLE, &client);
        let status = if let Some(q) = &question { q.clone() }
            else if self.ai.paused.get() { "Paused. The window is yours. Sign in, solve a CAPTCHA or look around, then let the AI go on.".into() }
            else if let Some(c) = &*self.ai.current.borrow() { format!("Now: {}", describe(&c.name, &c.args, &self.ai.using.borrow())) }
            else { "Waiting for the app. Press Pause before you use the page yourself.".into() };
        self.set_label(STATUS, &status);
        self.set_label(PRIMARY, if question.is_some() { "Allow" } else if self.ai.paused.get() { "Continue" } else { "Pause" });
        self.set_label(CANCEL, "Refuse");
        self.set_label(RUN, "Always allow on this site");
    }

    pub fn ai_layout(&self, area: RECT, y: i32, out: &mut Vec<(usize, RECT)>) {
        let px = |v| self.px(v);
        let (l, r, foot) = (area.left + px(16), area.right - px(16), area.bottom - px(50));
        out[0].1.right -= px(40);
        out.push((CLOSE, RECT { left: r - px(32), top: area.top + px(8), right: r, bottom: area.top + px(40) }));
        out.push((STATUS, RECT { left: l, top: y, right: r, bottom: y + px(72) }));
        let asking = self.ai.question.borrow().is_some();
        // The answers stand right under the question.
        let (top, half) = (y + px(78), (l + r) / 2);
        let (list, end) = if asking { (top + px(92), area.bottom - px(8)) } else { (top, foot - px(12)) };
        out.push((RESULTS, RECT { left: area.left + px(8), top: list, right: area.right - px(8), bottom: end.max(list) }));
        let y = if asking { top } else { foot };
        out.push((PRIMARY, RECT { left: l, top: y, right: if asking { half - px(4) } else { r }, bottom: y + px(34) }));
        if asking {
            out.push((CANCEL, RECT { left: half + px(4), top: y, right: r, bottom: y + px(34) }));
            out.push((RUN, RECT { left: l, top: y + px(42), right: r, bottom: y + px(76) }));
        }
    }

    pub fn ai_command(&'static self, id: usize) {
        let site = self.ai.question.borrow().as_ref().map(|q| q.1.clone());
        match (id, site) {
            (CLOSE, _) => return self.show_panel(View::Hidden),
            (PRIMARY, Some(_)) => self.ai.allowed.set(Some(true)),
            (CANCEL, Some(_)) => self.ai.allowed.set(Some(false)),
            (RUN, Some(site)) => {
                self.ai.trusted.borrow_mut().insert(site);
                self.ai.allowed.set(Some(true));
            }
            (PRIMARY, None) => {
                let pause = !self.ai.paused.get();
                self.ai.paused.set(pause);
                if pause {
                    self.ai_let_go();
                    self.focus_page();
                } else {
                    self.ai_note("The person used the window and then let you go on. The page may be another one now.");
                }
            }
            _ => {}
        }
        self.refresh_ai();
    }
}

/// What a call does, for the person.
fn describe(name: &str, args: &Value, using: &str) -> String {
    let word = |key: &str| args[key].as_str().unwrap_or_default().chars().take(80).collect::<String>();
    match name {
        "open" => format!("Open {}", word("address")),
        "read" => "Read the page".into(),
        "click" if using.is_empty() => "Click".into(),
        "click" => format!("Click {using:?}"),
        "type" => format!("Type {:?}{}", word("text"), if args["submit"] == true { " and press Enter" } else { "" }),
        "choose" => format!("Choose {:?}", word("option")),
        "press" => format!("Press {}", word("key")),
        "back" => "Go back".into(),
        "wait" => "Wait".into(),
        "screenshot" => "Take a picture of the page".into(),
        "problems" => "Look for errors in the page".into(),
        _ => name.into(),
    }
}
