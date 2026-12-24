//! Talks to the page in a tab, and to the pages embedded in it, through the engine's debugging protocol.

use crate::macros::Frame;
use crate::*;
use serde_json::{Value, json};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

/// Work that waits for answers of the engine. It goes on when an answer comes in, on the window's thread.
struct Task(RefCell<Option<Pin<Box<dyn Future<Output = ()>>>>>);

thread_local!(static CURRENT: RefCell<Option<Rc<Task>>> = const { RefCell::new(None) });

fn go_on(task: &Rc<Task>) {
    let Ok(mut work) = task.0.try_borrow_mut() else { return };
    let outer = CURRENT.replace(Some(task.clone()));
    let done = work.as_mut().is_some_and(|w| w.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready());
    CURRENT.replace(outer);
    if done {
        *work = None;
    }
}

/// An answer that comes later: what to call with it, and what to await for it.
pub fn later<T: 'static>() -> (impl FnOnce(T) + 'static, impl Future<Output = T>) {
    let slot = Rc::new(RefCell::new(None));
    let (task, put) = (CURRENT.with_borrow(Clone::clone), slot.clone());
    let answer = move |value| {
        put.replace(Some(value));
        if let Some(task) = task {
            go_on(&task);
        }
    };
    (answer, poll_fn(move |_| slot.take().map_or(Poll::Pending, Poll::Ready)))
}

pub fn spawn(work: impl Future<Output = ()> + 'static) {
    go_on(&Rc::new(Task(RefCell::new(Some(Box::pin(work))))));
}

fn start_call(web: &ICoreWebView2, session: &str, method: &str, params: Value, done: impl FnOnce(Option<Value>) + 'static) -> Result<()> {
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
        done(result.ok().and_then(|_| serde_json::from_str(&json).ok()));
        Ok(())
    }));
    let (method, params) = (HSTRING::from(method), HSTRING::from(params.to_string()));
    unsafe {
        if session.is_empty() {
            web.CallDevToolsProtocolMethod(&method, &params, &handler)
        } else {
            web.cast::<ICoreWebView2_11>()?.CallDevToolsProtocolMethodForSession(&HSTRING::from(session), &method, &params, &handler)
        }
    }
}

/// An embedded page that runs in a process of its own.
struct Session {
    id: String,
    /// Also the id of its topmost frame.
    target: String,
    /// Session of the page it is embedded in. Empty for the tab itself.
    parent: String,
}

/// A page or an embedded page, as it is now.
#[derive(Clone, Default, Debug)]
pub struct Place {
    pub session: String,
    pub id: String,
    /// Topmost of its session.
    root: bool,
    pub origin: String,
    pub url: String,
    pub name: String,
}

/// A page asked for a file.
#[derive(Clone)]
pub struct Chooser {
    pub session: String,
    pub frame: String,
    pub node: Value,
    pub many: bool,
}

pub enum Event {
    Recorded(String),
    Chooser(Chooser),
    /// Session, name and details of something a tool of the Lab watches.
    Seen(String, &'static str, Value),
}

/// What an engine is opened for, besides finding and using elements.
#[derive(Default)]
pub struct Want {
    /// This script runs in every page of the tab, in a script world the pages cannot see.
    pub recorder: Option<String>,
    /// Skiff answers when a page asks for a file, not the page's own dialog.
    pub files: bool,
    /// Tell about requests, errors and messages.
    pub watch: bool,
    /// Requests of scripts wait until they are told to go on.
    pub hold: bool,
}

const WATCHED: [&str; 10] = ["Network.requestWillBeSent", "Network.requestWillBeSentExtraInfo", "Network.responseReceived",
    "Network.loadingFinished", "Network.loadingFailed", "Network.webSocketCreated", "Network.webSocketFrameSent",
    "Runtime.exceptionThrown", "Page.javascriptDialogOpening", "Fetch.requestPaused"];

pub struct Engine {
    web: ICoreWebView2,
    want: Want,
    script: RefCell<Option<Value>>,
    sessions: RefCell<Vec<Session>>,
    events: RefCell<Vec<(ICoreWebView2DevToolsProtocolEventReceiver, i64)>>,
    closed: Cell<bool>,
}

impl Engine {
    pub fn open(web: &ICoreWebView2, want: Want, tell: impl Fn(Event) + 'static) -> Result<Rc<Engine>> {
        let engine = Rc::new(Engine { web: web.clone(), want, script: RefCell::default(), sessions: RefCell::default(), events: RefCell::default(), closed: Cell::default() });
        let tell = Rc::new(tell);
        let watched = if engine.want.watch { &WATCHED[..] } else { &[] };
        for name in ["Target.attachedToTarget", "Target.detachedFromTarget", "Page.fileChooserOpened", "Runtime.bindingCalled"].into_iter().chain(watched.iter().copied()) {
            let (e, tell) = (engine.clone(), tell.clone());
            let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let session = args.cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>()
                    .map(|a| text(|p| unsafe { a.SessionId(p) })).unwrap_or_default();
                if let Ok(event) = serde_json::from_str(&text(|p| unsafe { args.ParameterObjectAsJson(p) })) {
                    e.heard(name, session, event, &*tell);
                }
                Ok(())
            }));
            let mut token = 0;
            let added = unsafe {
                web.GetDevToolsProtocolEventReceiver(&HSTRING::from(name))
                    .and_then(|r| r.add_DevToolsProtocolEventReceived(&handler, &mut token).map(|_| r))
            };
            match added {
                Ok(receiver) => engine.events.borrow_mut().push((receiver, token)),
                Err(e) => {
                    engine.close();
                    return Err(e);
                }
            }
        }
        Ok(engine)
    }

    fn heard(self: &Rc<Self>, name: &'static str, session: String, event: Value, tell: &dyn Fn(Event)) {
        let word = |v: &Value| v.as_str().unwrap_or_default().to_string();
        match name {
            "Target.attachedToTarget" => {
                let id = word(&event["sessionId"]);
                self.sessions.borrow_mut().push(Session { id: id.clone(), target: word(&event["targetInfo"]["targetId"]), parent: session });
                let e = self.clone();
                spawn(async move {
                    e.prepare(&id).await;
                    e.call(&id, "Runtime.runIfWaitingForDebugger", json!({})).await;
                });
            }
            "Target.detachedFromTarget" => self.sessions.borrow_mut().retain(|s| event["sessionId"] != s.id.as_str()),
            "Page.fileChooserOpened" => tell(Event::Chooser(Chooser {
                session, frame: word(&event["frameId"]), node: event["backendNodeId"].clone(), many: event["mode"] == "selectMultiple" })),
            _ if event["name"] == "skiffRec" => tell(Event::Recorded(word(&event["payload"]))),
            _ if name != "Runtime.bindingCalled" => tell(Event::Seen(session, name, event)),
            _ => {}
        }
    }

    /// Makes a page and what is embedded in it reachable. False if recording is not possible there.
    pub async fn prepare(&self, session: &str) -> bool {
        self.call(session, "Page.enable", json!({})).await;
        // The page's own file dialog would wait for a person during a run, and would not tell the path while recording.
        if self.want.files {
            self.call(session, "Page.setInterceptFileChooserDialog", json!({ "enabled": true })).await;
        }
        if self.want.watch {
            self.call(session, "Network.enable", json!({ "maxPostDataSize": 100_000 })).await;
            self.call(session, "Runtime.enable", json!({})).await;
        }
        if self.want.hold {
            self.call(session, "Fetch.enable", json!({ "patterns": [{ "resourceType": "XHR" }, { "resourceType": "Fetch" }] })).await;
        }
        // While watching, embedded pages wait for that, so that nothing they do at the start is missed.
        self.call(session, "Target.setAutoAttach", json!({ "autoAttach": true, "waitForDebuggerOnStart": self.want.watch, "flatten": true,
            "filter": [{ "type": "iframe" }] })).await;
        let Some(source) = &self.want.recorder else { return true };
        self.call(session, "Runtime.enable", json!({})).await;
        self.call(session, "Runtime.addBinding", json!({ "name": "skiffRec", "executionContextName": "skiff" })).await;
        let added = self.call(session, "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": source, "worldName": "skiff", "runImmediately": true })).await;
        let id = added.map(|a| a["identifier"].clone()).filter(Value::is_string);
        let ready = id.is_some();
        if session.is_empty() {
            self.script.replace(id);
        }
        ready
    }

    /// Lets go of the tab. The sessions of embedded pages take their own scripts with them.
    pub fn close(&self) {
        self.closed.set(true);
        for (receiver, token) in self.events.take() {
            let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
        }
        self.sessions.take();
        let off = |method, params| { let _ = start_call(&self.web, "", method, params, |_| {}); };
        if let Some(id) = self.script.take() {
            off("Page.removeScriptToEvaluateOnNewDocument", json!({ "identifier": id }));
        }
        if self.want.recorder.is_some() {
            off("Runtime.removeBinding", json!({ "name": "skiffRec" }));
        }
        if self.want.hold {
            off("Fetch.disable", json!({}));
        }
        if self.want.watch {
            off("Network.disable", json!({}));
        }
        if self.want.watch || self.want.recorder.is_some() {
            off("Runtime.disable", json!({}));
        }
        off("Target.setAutoAttach", json!({ "autoAttach": false, "waitForDebuggerOnStart": false, "flatten": true }));
        off("Page.setInterceptFileChooserDialog", json!({ "enabled": false }));
        off("Page.disable", json!({}));
    }

    pub async fn call(&self, session: &str, method: &str, params: Value) -> Option<Value> {
        // Work that was under way must not switch things on again.
        if self.closed.get() {
            return None;
        }
        let (put, answer) = later();
        start_call(&self.web, session, method, params, put).ok()?;
        answer.await
    }

    /// Sends input to the tab. The engine passes it on to the embedded page under it, or the one with the focus.
    pub fn input(&self, method: &str, params: Value) {
        self.tell("", method, params);
    }

    /// Like `call`, for when the answer does not matter.
    pub fn tell(&self, session: &str, method: &str, params: Value) {
        if self.closed.get() {
            return;
        }
        let _ = start_call(&self.web, session, method, params, |_| {});
    }

    /// The page of that session first, then what is embedded in it and runs in the same process.
    pub async fn places(&self, session: &str) -> Vec<Place> {
        let mut all = vec![];
        if let Some(tree) = self.call(session, "Page.getFrameTree", json!({})).await {
            add_places(&tree["frameTree"], session, true, &mut all);
        }
        all
    }

    /// Everything embedded that runs in other processes. One that hangs never answers, so ask only when needed.
    pub async fn far_places(&self) -> Vec<Place> {
        let sessions: Vec<_> = self.sessions.borrow().iter().map(|s| s.id.clone()).collect();
        let mut all = vec![];
        for session in sessions {
            all.extend(self.places(&session).await);
        }
        all
    }

    /// Runs code in Skiff's own script world of that page.
    pub async fn evaluate(&self, place: &Place, code: &str) -> Option<Value> {
        let world = self.call(&place.session, "Page.createIsolatedWorld", json!({ "frameId": place.id, "worldName": "skiff" })).await?;
        let mut answer = self.call(&place.session, "Runtime.evaluate",
            json!({ "expression": code, "contextId": world["executionContextId"], "returnByValue": true })).await?;
        Some(answer["result"]["value"].take())
    }

    /// Turns a point of an embedded page into a point of the tab. None if something covers it there.
    pub async fn in_tab(&self, place: &Place, mut x: f64, mut y: f64) -> Option<(f64, f64)> {
        if !place.root {
            self.out_of_frame(&place.session, &place.id, &mut x, &mut y, true).await?;
        }
        let mut session = place.session.clone();
        while !session.is_empty() {
            let (target, parent) = self.sessions.borrow().iter().find(|s| s.id == session).map(|s| (s.target.clone(), s.parent.clone()))?;
            self.out_of_frame(&parent, &target, &mut x, &mut y, false).await?;
            session = parent;
        }
        Some((x, y))
    }

    async fn out_of_frame(&self, session: &str, frame: &str, x: &mut f64, y: &mut f64, same_process: bool) -> Option<()> {
        let owner = self.call(session, "DOM.getFrameOwner", json!({ "frameId": frame })).await?["backendNodeId"].take();
        let model = self.call(session, "DOM.getBoxModel", json!({ "backendNodeId": owner })).await?;
        // The page around it may have scaled or turned it. The corners show how.
        let model = &model["model"];
        let (content, border) = (&model["content"], &model["border"]);
        let side = |to: usize, size: &str| Some((border[to].as_f64()? - border[to % 2].as_f64()?) / model[size].as_f64().filter(|s| *s > 0.0)?);
        let (px, py) = (*x, *y);
        *x = content[0].as_f64()? + px * side(2, "width")? + py * side(6, "height")?;
        *y = content[1].as_f64()? + px * side(3, "width")? + py * side(7, "height")?;
        // What is under the point counts from the top of the document, not of the window.
        let view = self.call(session, "Page.getLayoutMetrics", json!({})).await?["cssLayoutViewport"].take();
        let (left, top) = (view["pageX"].as_f64()?, view["pageY"].as_f64()?);
        let hit = self.call(session, "DOM.getNodeForLocation",
            json!({ "x": (*x + left).round() as i64, "y": (*y + top).round() as i64 })).await?;
        (if same_process { hit["frameId"] == frame } else { hit["backendNodeId"] == owner }).then_some(())
    }
}

fn add_places(tree: &Value, session: &str, root: bool, all: &mut Vec<Place>) {
    let word = |key: &str| tree["frame"][key].as_str().unwrap_or_default().to_string();
    all.push(Place { session: session.into(), id: word("id"), root, origin: word("securityOrigin"), url: word("url"), name: word("name") });
    for child in tree["childFrames"].as_array().into_iter().flatten() {
        add_places(child, session, false, all);
    }
}

/// Finds the embedded page a step was recorded in. The error says why it is not clear.
pub fn pick<'a>(places: &'a [Place], frame: &Frame, origin: &str) -> std::result::Result<&'a Place, &'static str> {
    let same = |p: &&Place, path: bool, name: bool| {
        // Pages without an address take over the origin of the page around them. The script checks it.
        let about = p.url.starts_with("about:");
        (about || p.origin == origin) && (!(path || about) || path_of(&p.url) == frame.path) && (!name || p.name == frame.name)
    };
    let embedded = places.get(1..).unwrap_or_default();
    for (path, name) in [(true, true), (true, false), (false, false)] {
        let mut found = embedded.iter().filter(|p| same(p, path, name));
        if let Some(first) = found.next() {
            return if found.next().is_some() { Err("frames") } else { Ok(first) };
        }
    }
    Err("frame")
}

/// Same as `location.pathname`.
fn path_of(url: &str) -> &str {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |i| &rest[i..]),
        None => url.strip_prefix("about:").unwrap_or(url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_page_is_found_only_when_it_is_clear_which() {
        let place = |origin: &str, url: &str, name: &str| Place { origin: origin.into(), url: url.into(), name: name.into(), ..Default::default() };
        let (a, b) = ("https://a.com", "https://b.com");
        let frame = |path: &str, name: &str| Frame { path: path.into(), name: name.into(), parents: vec![] };
        let page = [place(a, "https://a.com/form", ""), place(b, "https://b.com/form?x=1", "one"), place(b, "https://b.com/form", "two"),
            place(b, "https://b.com/ad", ""), place(a, "about:srcdoc", "")];
        assert_eq!(pick(&page, &frame("/form", "two"), b).unwrap().name, "two");
        assert_eq!(pick(&page, &frame("/form", "gone"), b).unwrap_err(), "frames");
        assert_eq!(pick(&page, &frame("/ad", "x"), b).unwrap().url, "https://b.com/ad");
        assert_eq!(pick(&page, &frame("srcdoc", ""), a).unwrap().url, "about:srcdoc");
        assert_eq!(pick(&page, &frame("/form", ""), a).unwrap_err(), "frame", "the page itself is not embedded");
        assert_eq!(pick(&page[..4], &frame("/moved", ""), b).unwrap_err(), "frames");
        assert_eq!(path_of("https://a.com?q=/x"), "/");
    }
}
