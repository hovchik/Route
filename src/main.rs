#![windows_subsystem = "windows"]

mod ai;
mod automation;
mod engine;
mod lab;
mod history;
mod macros;
mod mcp;
mod panel;
mod policy;
mod store;
mod suggest;
mod tools;
mod ui;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use automation::Auto;
use macros::Action;
use panel::View;
use policy::{Command, HttpAction, TabAction};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows::core::{Error, Result};

const NAME: &str = "Skiff";
const BLANK: &str = "about:blank";

// Work that must not run inside an engine callback is posted to the window instead.
const MSG_KEY: u32 = WM_APP + 1;
const MSG_CLOSE_TAB: u32 = WM_APP + 2;
const MSG_INSECURE: u32 = WM_APP + 3;
const MSG_BROWSER_DIED: u32 = WM_APP + 4;
const MSG_NOTICE: u32 = WM_APP + 5;
const MSG_HOME: u32 = WM_APP + 6;
const MSG_CHOOSER: u32 = WM_APP + 7;
const MSG_NO_RECORDING: u32 = WM_APP + 8;
const MSG_AI: u32 = WM_APP + 9;

// Notification results, WM_USER + 4 and + 5.
const NIN_BALLOONTIMEOUT: u32 = 0x404;
const NIN_BALLOONUSERCLICK: u32 = 0x405;

const TIMER_SLEEP: usize = 1;
const TIMER_PLAY: usize = 2;
const TIMER_NOTICE: usize = 3;
const TIMER_THEME: usize = 4;
const TIMER_CSS: usize = 5;
const TIMER_JS: usize = 6;
const TIMER_TRAIL: usize = 7;
const TIMER_AI: usize = 8;

/// Result of a run the user stopped.
const STOPPED: &str = "Stopped by you.";
const DIED: &str = "The browser engine stopped.";

const ID_TABS: usize = 100;
const ID_NEW: usize = 101;
const ID_BACK: usize = 102;
const ID_FORWARD: usize = 103;
const ID_RELOAD: usize = 104;
const ID_ADDRESS: usize = 105;
const ID_DOWNLOADS: usize = 106;
const ID_SECURE: usize = 107;
const ID_REC: usize = 108;
const ID_MENU: usize = 109;

/// True when a reload would lose something the user typed.
/// shortcut: input inside cross-origin iframes is not seen, check each frame if that loses work.
const DIRTY_JS: &str = "(() => { try {
  const edited = d => d.designMode === 'on' || !!d.querySelector('[contenteditable]:not([contenteditable=false i])')
    || [...d.querySelectorAll('textarea,input:not([type=hidden]):not([type=submit]):not([type=button])')]
      .some(e => /^(checkbox|radio)$/.test(e.type) ? e.checked !== e.defaultChecked : e.value !== e.defaultValue)
    || [...d.querySelectorAll('iframe')].some(f => { try { return f.contentDocument && edited(f.contentDocument) } catch { return false } });
  return edited(document) } catch { return true } })()";

type Page = (ICoreWebView2Controller, ICoreWebView2);

struct Tab {
    id: usize,
    title: RefCell<String>,
    url: RefCell<String>,
    /// None while unloaded or still being created.
    view: RefCell<Option<Page>>,
    creating: Cell<bool>,
    closed: Cell<bool>,
    /// Waiting for the page's own "leave site?" check before closing.
    closing: Cell<bool>,
    /// http URLs upgraded in the current navigation chain.
    tried: RefCell<Vec<String>>,
    failed: Cell<bool>,
    loading: Cell<bool>,
    /// A navigation has begun, but the old page is still there.
    leaving: Cell<bool>,
    navigation: Cell<u64>,
    /// The current navigation became a download, which the engine reports as a failed page.
    became_download: Cell<bool>,
    /// Shows the new-tab page instead of the web page.
    home: Cell<bool>,
    /// Being recorded or run by a macro.
    automated: Cell<bool>,
    uses_media: Cell<bool>,
    dirty: Cell<bool>,
    downloads: RefCell<Vec<ICoreWebView2DownloadOperation>>,
    idle_since: Cell<Instant>,
    /// Tab to go back to when this one closes.
    return_to: Cell<Option<usize>>,
    /// Address that was noted as visited last.
    remembered: RefCell<String>,
}

impl Tab {
    fn view(&self) -> Option<Page> {
        self.view.borrow().clone()
    }
    fn asleep(&self) -> bool {
        self.view()
            .and_then(|(_, w)| w.cast::<ICoreWebView2_3>().ok())
            .is_some_and(|w| flag(|p| unsafe { w.IsSuspended(p) }))
    }
    fn has_download(&self, wanted: COREWEBVIEW2_DOWNLOAD_STATE) -> bool {
        self.downloads.borrow().iter().any(|d| {
            let mut state = COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED;
            unsafe { d.State(&mut state) }.is_ok() && state == wanted
        })
    }
    fn downloading(&self) -> bool {
        self.has_download(COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS)
    }
    fn download_failed(&self) -> bool {
        self.has_download(COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED)
    }
    fn busy(&self) -> bool {
        let audio = self
            .view()
            .and_then(|(_, w)| w.cast::<ICoreWebView2_8>().ok())
            .is_some_and(|w| flag(|p| unsafe { w.IsDocumentPlayingAudio(p) }));
        audio || self.automated.get() || self.uses_media.get() || self.downloading()
    }
}

struct App {
    private: bool,
    /// Runs a private macro, which must not share the sign-ins of open private windows.
    apart: bool,
    /// Started by the scheduler to run one macro.
    unattended: bool,
    exit_code: Cell<i32>,
    /// Why the engine did not start, for an unattended run.
    start_error: RefCell<String>,
    hwnd: HWND,
    tab_bar: HWND,
    address: HWND,
    tips: HWND,
    icon: HICON,
    theme: Cell<ui::Theme>,
    fonts: Cell<ui::Fonts>,
    /// Tab under the mouse, and whether the mouse is on its close mark.
    hot_tab: Cell<Option<(usize, bool)>>,
    hot_caption: Cell<u32>,
    pressed_caption: Cell<u32>,
    /// Control to return to when the window is activated again.
    last_focus: Cell<HWND>,
    secure: Cell<&'static str>,
    auto: RefCell<Option<Auto>>,
    panel: panel::Panel,
    lab: tools::Lab,
    suggest: suggest::Suggest,
    ai: ai::Ai,
    env: RefCell<Option<ICoreWebView2Environment>>,
    tabs: RefCell<Vec<Rc<Tab>>>,
    active: Cell<usize>,
    next_id: Cell<usize>,
    closed_urls: RefCell<Vec<String>>,
    /// Hosts the user accepted or refused over plain http, for this run only.
    http_allowed: RefCell<HashSet<String>>,
    http_refused: RefCell<HashSet<String>>,
    fullscreen: Cell<Option<WINDOWPLACEMENT>>,
    address_focused: Cell<bool>,
    /// The next Inspect or Console key is for the engine, not for us.
    passing_key: Cell<bool>,
}

thread_local!(static APP: OnceCell<&'static App> = const { OnceCell::new() });

fn flag(f: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
    let mut b = BOOL(0);
    f(&mut b).is_ok() && b.as_bool()
}

fn text(f: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut p = PWSTR::null();
    let _ = f(&mut p);
    take_pwstr(p)
}

fn main() -> Result<()> {
    let (mut private, mut show_macros, mut mcp, mut quiet, mut run, mut url) = (false, false, false, false, None, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--private" => private = true,
            "--macros" => show_macros = true,
            "--mcp" => mcp = true,
            "--macro" | "--run" => (quiet, run) = (arg == "--macro", Some(args.next().unwrap_or_default())),
            _ => url = policy::resolve_input(&arg),
        }
    }
    let run = match run.map(|id| store::load(&id)) {
        Some(None) => std::process::exit(2), // the macro was deleted
        found => found.flatten(),
    };
    let code = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let app = App::create(private, run.as_ref().is_some_and(|m| m.private), quiet, mcp)?;
        if !mcp {
            app.start_engine();
            app.new_tab(url.as_deref().unwrap_or(BLANK), true);
        }
        if let Some(mac) = run {
            app.play(mac);
        }
        if mcp {
            app.ai_listen();
        } else if quiet {
            // Behind the other windows, so it does not get in the way.
            let _ = SetWindowPos(app.hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        } else {
            let _ = ShowWindow(app.hwnd, SW_SHOWDEFAULT);
            app.focus_content();
            if show_macros {
                app.show_panel(View::List);
            }
            if !private {
                store::follow_moved_program();
            }
        }
        SetTimer(Some(app.hwnd), TIMER_SLEEP, 15_000, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if app.pre_translate(&msg) || IsDialogMessageW(app.hwnd, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        app.exit_code.get()
    };
    std::process::exit(code)
}

impl App {
    unsafe fn create(private: bool, apart: bool, unattended: bool, ai: bool) -> Result<&'static App> {
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let icon = LoadIconW(Some(instance), PCWSTR(1 as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: w!("SkiffWindow"),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: icon,
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT, class.lpszClassName, &HSTRING::from(NAME),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT,
                None, None, Some(instance), None,
            )?;
            let tips = CreateWindowExW(WS_EX_TOPMOST, w!("tooltips_class32"), None, WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                0, 0, 0, 0, Some(hwnd), None, Some(instance), None)?;
            let mut app = App {
                private: private || apart,
                apart,
                unattended,
                exit_code: Cell::new(0),
                start_error: RefCell::default(),
                hwnd,
                tab_bar: HWND::default(),
                address: HWND::default(),
                tips,
                icon,
                theme: Cell::new(ui::Theme::load(private || apart)),
                fonts: Cell::default(),
                hot_tab: Cell::default(),
                hot_caption: Cell::default(),
                pressed_caption: Cell::default(),
                last_focus: Cell::default(),
                secure: Cell::new(""),
                auto: RefCell::default(),
                panel: Default::default(),
                lab: Default::default(),
                suggest: Default::default(),
                ai: ai::Ai::new(ai),
                env: RefCell::default(),
                tabs: RefCell::default(),
                active: Cell::new(0),
                next_id: Cell::new(1),
                closed_urls: RefCell::default(),
                http_allowed: RefCell::default(),
                http_refused: RefCell::default(),
                fullscreen: Cell::new(None),
                address_focused: Cell::new(false),
                passing_key: Cell::new(false),
            };
            let stop = WS_TABSTOP.0;
            let button = w!("BUTTON");
            app.tab_bar = app.create_child(w!("SysTabControl32"), "Tabs", ID_TABS, TCS_FIXEDWIDTH | TCS_FOCUSNEVER | TCS_TOOLTIPS)?;
            for (text, id) in [("New tab", ID_NEW), ("Back", ID_BACK), ("Forward", ID_FORWARD), ("Reload", ID_RELOAD)] {
                app.create_child(button, text, id, stop)?;
            }
            app.create_child(w!("STATIC"), "", ID_SECURE, 0xD /* SS_OWNERDRAW */)?;
            app.address = app.create_child(w!("EDIT"), "", ID_ADDRESS, stop | ES_AUTOHSCROLL as u32)?;
            for (text, id) in [("Record a macro", ID_REC), ("Downloads", ID_DOWNLOADS), ("Menu", ID_MENU)] {
                app.create_child(button, text, id, stop)?;
            }
            app.create_panel()?;
            app.create_suggest()?;
            let app: &'static App = Box::leak(Box::new(app));
            app.send(app.address, EM_SETCUEBANNER, 1, w!("Search or enter address").as_ptr() as isize);
            app.send(app.address, EM_SETLIMITTEXT, 0, 0);
            for (id, tip) in [(ID_NEW, w!("New tab (Ctrl+T)")), (ID_BACK, w!("Back (Alt+Left)")), (ID_FORWARD, w!("Forward (Alt+Right)")),
                (ID_RELOAD, w!("Reload (Ctrl+R)")), (ID_REC, w!("Record or stop a macro")), (ID_DOWNLOADS, w!("Downloads (Ctrl+J)")),
                (ID_MENU, w!("Menu (Alt+F)"))] {
                let info = TTTOOLINFOW { cbSize: size_of::<TTTOOLINFOW>() as u32, uFlags: TTF_IDISHWND | TTF_SUBCLASS, hwnd,
                    uId: app.ctl(id).0 as usize, lpszText: PWSTR(tip.as_ptr() as _), ..Default::default() };
                app.send(tips, TTM_ADDTOOLW, 0, &info as *const _ as isize);
            }
            let _ = SetWindowSubclass(app.tab_bar, Some(tab_bar_proc), 1, 0);
            APP.with(|a| { let _ = a.set(app); });
            app.apply_theme();
            app.set_font();
            app.refresh_home();
            // Now that the window procedure answers, let it take over the title bar.
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            Ok(app)
        }
    }

    fn create_child(&self, class: PCWSTR, text: &str, id: usize, style: u32) -> Result<HWND> {
        unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), class, &HSTRING::from(text), WS_CHILD | WINDOW_STYLE(style),
                0, 0, 0, 0, Some(self.hwnd), Some(HMENU(id as _)), None, None)
        }
    }

    fn ctl(&self, id: usize) -> HWND {
        unsafe { GetDlgItem(Some(self.hwnd), id as i32) }.unwrap_or_default()
    }

    fn label_of(&self, id: usize) -> String {
        let c = self.ctl(id);
        let mut buffer = vec![0; unsafe { GetWindowTextLengthW(c) } as usize + 1];
        let len = unsafe { GetWindowTextW(c, &mut buffer) } as usize;
        String::from_utf16_lossy(&buffer[..len])
    }

    fn set_label(&self, id: usize, text: &str) {
        if self.label_of(id) != text {
            let _ = unsafe { SetWindowTextW(self.ctl(id), &HSTRING::from(text)) };
        }
    }

    // ---- engine ----

    fn start_engine(&'static self) {
        let options = CoreWebView2EnvironmentOptions::default();
        // Keeps crash dumps on this PC instead of sending them to Microsoft.
        unsafe { options.set_is_custom_crash_reporting_enabled(true) };
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let data = format!("{}\\Skiff", std::env::var("LOCALAPPDATA").unwrap_or_default());
        let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, env| {
            match result.and(env.ok_or_else(|| E_POINTER.into())) {
                Ok(env) => {
                    *self.env.borrow_mut() = Some(env);
                    if let Some(tab) = self.active_tab() {
                        self.ensure_view(&tab, None);
                    }
                }
                Err(e) => self.engine_missing(&e),
            }
            Ok(())
        }));
        let started = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(data), &options, &done)
        };
        if let Err(e) = started {
            self.engine_missing(&e);
        }
    }

    fn engine_missing(&'static self, e: &Error) {
        if self.unattended {
            // Not from here: the run may not have begun yet.
            self.start_error.replace(format!("The browser engine could not start. {}", e.message()));
            return;
        }
        self.ask(&format!("The WebView2 engine could not start. Install or repair the \
            Microsoft Edge WebView2 Runtime, then open {NAME} again.\n\n{e}"), MB_OK | MB_ICONERROR);
        unsafe { PostQuitMessage(1) };
    }

    /// Creates the page for a tab. `popup` is the page request that opened the tab, if any.
    fn ensure_view(
        &'static self,
        tab: &Rc<Tab>,
        popup: Option<(ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral)>,
    ) {
        let env = self.env.borrow().clone();
        let Some(env) = env.filter(|_| tab.view.borrow().is_none() && !tab.creating.get()) else {
            return;
        };
        tab.creating.set(true);
        let t = tab.clone();
        let release = popup.as_ref().map(|(_, d)| d.clone());
        let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
            t.creating.set(false);
            let ready = result
                .and(controller.ok_or_else(|| E_POINTER.into()))
                .and_then(|c| self.attach(&t, c, popup.as_ref().map(|(args, _)| args)));
            if let Some((_, deferral)) = popup {
                unsafe { deferral.Complete()? };
            }
            if let Err(e) = ready {
                *t.title.borrow_mut() = "Could not open tab".into();
                if self.unattended {
                    self.engine_missing(&e);
                }
                self.refresh(&t);
                return Err(e);
            }
            Ok(())
        }));
        let start = || unsafe {
            let env = env.cast::<ICoreWebView2Environment10>()?;
            let options = env.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(self.private)?;
            if self.apart {
                options.SetProfileName(w!("Macro"))?;
            }
            if self.ai.on {
                options.SetProfileName(w!("AI"))?;
            }
            env.CreateCoreWebView2ControllerWithOptions(self.hwnd, &options, &done)
        };
        if let Err(e) = start() {
            tab.creating.set(false);
            if self.unattended {
                self.engine_missing(&e);
            }
            if let Some(d) = release {
                let _ = unsafe { d.Complete() };
            }
        }
    }

    fn attach(
        &'static self,
        tab: &Rc<Tab>,
        controller: ICoreWebView2Controller,
        popup: Option<&ICoreWebView2NewWindowRequestedEventArgs>,
    ) -> Result<()> {
        unsafe {
            if tab.closed.get() {
                return controller.Close();
            }
            let web = controller.CoreWebView2()?;
            // Hardening must succeed before any page loads, so errors here abort the tab.
            if let Err(e) = self.harden(&web).and_then(|_| self.listen(tab, &controller, &web)) {
                let _ = controller.Close();
                return Err(e);
            }
            *tab.view.borrow_mut() = Some((controller.clone(), web.clone()));
            let active = self.active.get() == tab.id;
            controller.SetIsVisible(active && !tab.home.get() && !IsIconic(self.hwnd).as_bool())?;
            self.layout();
            if let Some(args) = popup {
                args.SetNewWindow(&web)?;
            } else {
                let url = tab.url.borrow().clone();
                if url != BLANK {
                    self.navigate(tab, &url);
                    if active && !self.address_focused.get() && self.panel.view.get() == View::Hidden {
                        self.focus_content();
                    }
                }
            }
        }
        Ok(())
    }

    fn harden(&self, web: &ICoreWebView2) -> Result<()> {
        unsafe {
            let settings = web.Settings()?;
            // Pages get no channel to this program.
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.cast::<ICoreWebView2Settings4>()?.SetIsPasswordAutosaveEnabled(false)?;
            settings.cast::<ICoreWebView2Settings4>()?.SetIsGeneralAutofillEnabled(false)?;
            settings.cast::<ICoreWebView2Settings8>()?.SetIsReputationCheckingRequired(true)?;
            web.cast::<ICoreWebView2_13>()?
                .Profile()?
                .cast::<ICoreWebView2Profile3>()?
                .SetPreferredTrackingPreventionLevel(COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT)
        }
    }

    fn listen(&'static self, tab: &Rc<Tab>, controller: &ICoreWebView2Controller, web: &ICoreWebView2) -> Result<()> {
        let mut token = 0;
        // Handlers hold the tab, the tab holds the view: `drop_view` breaks that cycle.
        macro_rules! on {
            ($source:expr, $add:ident, $handler:ident, |$t:ident, $args:ident| $body:expr) => {{
                let $t = tab.clone();
                $source.$add(
                    &$handler::create(Box::new(move |_, $args| {
                        let Some($args) = $args else { return Ok(()) };
                        $body
                    })),
                    &mut token,
                )?;
            }};
            ($source:expr, $add:ident, $handler:ident, |$t:ident| $body:expr) => {{
                let $t = tab.clone();
                $source.$add(&$handler::create(Box::new(move |_, _| { $body; Ok(()) })), &mut token)?;
            }};
        }
        unsafe {
            on!(web, add_NavigationStarting, NavigationStartingEventHandler, |t, args| self.nav_starting(&t, &args));
            // Cancelling a navigation does not stop its first request from leaving, this does.
            // It also blocks http frames from hosts the user has not accepted.
            web.AddWebResourceRequestedFilter(w!("http://*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT)?;
            on!(web, add_WebResourceRequested, WebResourceRequestedEventHandler, |_t, args| {
                let url = text(|p| args.Request()?.Uri(p));
                if self.http_action(&url, &[]) != HttpAction::Allow
                    && let Some(env) = self.env.borrow().as_ref()
                {
                    args.SetResponse(&env.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?)?;
                }
                Ok(())
            });
            on!(web, add_ContentLoading, ContentLoadingEventHandler, |t| t.leaving.set(false));
            on!(web, add_NavigationCompleted, NavigationCompletedEventHandler, |t, args| self.nav_completed(&t, &args));
            on!(web, add_SourceChanged, SourceChangedEventHandler, |t| {
                if let Some((_, w)) = t.view() {
                    *t.url.borrow_mut() = text(|p| w.Source(p));
                    self.refresh(&t);
                }
            });
            on!(web, add_HistoryChanged, HistoryChangedEventHandler, |t| self.refresh(&t));
            on!(web, add_DocumentTitleChanged, DocumentTitleChangedEventHandler, |t| {
                if let Some((_, w)) = t.view() {
                    *t.title.borrow_mut() = text(|p| w.DocumentTitle(p)).chars().take(200).collect();
                    // Many sites change page without loading one. The new title shows it.
                    if !t.loading.get() && !t.failed.get() {
                        self.remember(&t);
                    }
                    self.refresh(&t);
                }
            });
            on!(web, add_NewWindowRequested, NewWindowRequestedEventHandler, |t, args| {
                args.SetHandled(true)?;
                // Popups the user did not click for are blocked.
                if flag(|p| args.IsUserInitiated(p)) {
                    if t.automated.get() {
                        // A macro lives in one tab, so while recording and running nothing opens elsewhere.
                        let url = text(|p| args.Uri(p));
                        if url.starts_with("http") {
                            self.navigate(&t, &url);
                        }
                        return Ok(());
                    }
                    let deferral = args.GetDeferral()?;
                    let background = GetAsyncKeyState(VK_CONTROL.0 as i32) < 0;
                    let new = self.add_tab(BLANK, !background);
                    new.home.set(false);
                    self.layout();
                    self.ensure_view(&new, Some((args, deferral)));
                }
                Ok(())
            });
            on!(web, add_PermissionRequested, PermissionRequestedEventHandler, |t, args| {
                // The engine asks the user. These are never remembered, so every use asks again.
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                if self.playing().is_some_and(|p| p.tab.id == t.id) || (self.ai.on && t.automated.get()) {
                    return args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY);
                }
                let media = kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA || kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE;
                if media || kind == COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION {
                    args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()?.SetSavesInProfile(false)?;
                }
                if media {
                    t.uses_media.set(true); // a call must not be put to sleep
                }
                Ok(())
            });
            on!(web, add_ContainsFullScreenElementChanged, ContainsFullScreenElementChangedEventHandler, |t| {
                // The person must always see the panel of an AI app.
                if let Some((_, w)) = t.view().filter(|_| self.active.get() == t.id && !(self.ai.on && t.automated.get())) {
                    self.set_fullscreen(flag(|p| w.ContainsFullScreenElement(p)));
                }
            });
            on!(web, add_WindowCloseRequested, WindowCloseRequestedEventHandler, |t| {
                // A page must not end a recording or a run.
                if !t.automated.get() {
                    self.post(MSG_CLOSE_TAB, t.id, 2);
                }
            });
            on!(web, add_ProcessFailed, ProcessFailedEventHandler, |_t, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                args.ProcessFailedKind(&mut kind)?;
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                    self.post(MSG_BROWSER_DIED, 0, 0);
                }
                Ok(())
            });
            on!(web.cast::<ICoreWebView2_4>()?, add_DownloadStarting, DownloadStartingEventHandler, |t, args| {
                if self.ai.on && t.automated.get() {
                    self.ai_note("The page offered a file. Only the person can download files, after pressing Pause in the Skiff window.");
                    (t.loading.set(false), t.leaving.set(false));
                    t.became_download.set(true);
                    return args.SetCancel(true);
                }
                t.downloads.borrow_mut().push(args.DownloadOperation()?);
                t.became_download.set(true);
                t.loading.set(false);
                t.leaving.set(false);
                t.failed.set(false);
                self.refresh(&t);
                Ok(())
            });
            on!(web.cast::<ICoreWebView2_14>()?, add_ServerCertificateErrorDetected,
                ServerCertificateErrorDetectedEventHandler,
                |_t, args| args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL));
            on!(controller, add_AcceleratorKeyPressed, AcceleratorKeyPressedEventHandler, |_t, args| {
                let (mut kind, mut vk) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0);
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut vk)?;
                let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                if down && self.shortcut(vk) {
                    args.SetHandled(true)?;
                }
                Ok(())
            });
            on!(controller, add_GotFocus, FocusChangedEventHandler, |_t| self.address_focused.set(false));
            on!(controller, add_MoveFocusRequested, MoveFocusRequestedEventHandler, |_t, args| {
                self.focus_address();
                args.SetHandled(true)
            });
        }
        Ok(())
    }

    fn http_action(&self, url: &str, tried: &[String]) -> HttpAction {
        policy::http_action(url, tried, |h| self.http_allowed.borrow().contains(h))
    }

    fn nav_starting(&self, tab: &Rc<Tab>, args: &ICoreWebView2NavigationStartingEventArgs) -> Result<()> {
        let url = text(|p| unsafe { args.Uri(p) });
        let mut navigation = 0;
        unsafe { args.NavigationId(&mut navigation)? };
        if tab.closing.replace(false) && url == BLANK {
            // The page agreed to be left, so the tab can go.
            self.post(MSG_CLOSE_TAB, tab.id, 1);
            return unsafe { args.SetCancel(true) };
        }
        tab.uses_media.set(false);
        tab.failed.set(false);
        tab.loading.set(true);
        tab.became_download.set(false);
        tab.leaving.set(true);
        tab.navigation.set(navigation);
        self.leave_home(tab, &url);
        let action = self.http_action(&url, &tab.tried.borrow());
        match action {
            HttpAction::Allow => Ok(()),
            HttpAction::Upgrade(https) => {
                unsafe { args.SetCancel(true)? };
                tab.tried.borrow_mut().push(url);
                match tab.view() {
                    Some((_, web)) => unsafe { web.Navigate(&HSTRING::from(https)) },
                    None => Ok(()),
                }
            }
            HttpAction::Warn => {
                tab.tried.borrow_mut().push(url);
                self.post(MSG_INSECURE, tab.id, 0);
                unsafe { args.SetCancel(true) }
            }
        }
    }

    fn nav_completed(&'static self, tab: &Rc<Tab>, args: &ICoreWebView2NavigationCompletedEventArgs) -> Result<()> {
        unsafe {
            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
            args.WebErrorStatus(&mut status)?;
            // An error page such as 404 still means the server was reached.
            let mut http = 0;
            args.cast::<ICoreWebView2NavigationCompletedEventArgs2>()?.HttpStatusCode(&mut http)?;
            // The end of a navigation that was already replaced by another one says nothing.
            let mut navigation = 0;
            args.NavigationId(&mut navigation)?;
            if navigation == tab.navigation.get() {
                tab.loading.set(false);
                tab.leaving.set(false);
                self.lab_page_ready(tab);
            }
            if navigation == tab.navigation.get() && flag(|p| args.IsSuccess(p)) && http < 400 {
                self.remember(tab);
            }
            if flag(|p| args.IsSuccess(p)) || http != 0 {
                tab.tried.borrow_mut().clear();
            } else if status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED && !tab.became_download.get() {
                tab.failed.set(true);
                if !tab.tried.borrow().is_empty() {
                    self.post(MSG_INSECURE, tab.id, 0);
                }
            }
        }
        self.refresh(tab);
        Ok(())
    }

    /// HTTPS did not work for this site: let the user decide.
    fn warn_insecure(&'static self, id: usize) {
        let Some(tab) = self.tab(id) else { return };
        let Some(url) = tab.tried.take().pop() else { return };
        let host = policy::host_of(&url).to_string();
        if self.playing().is_some_and(|p| p.tab.id == id) && !self.http_allowed.borrow().contains(&host) {
            return self.end_play(&format!("{host} did not offer a secure connection."));
        }
        // A background or refused page must not be able to nag.
        if self.active.get() != id || self.http_refused.borrow().contains(&host) {
            return;
        }
        let question = format!("{host} did not offer a secure connection.\n\nAnyone on the network could read \
            or change what you see and send there. Open it anyway?");
        if self.ask(&question, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) == IDYES {
            self.http_allowed.borrow_mut().insert(host);
            self.navigate(&tab, &url);
        } else {
            self.http_refused.borrow_mut().insert(host);
        }
    }

    fn browser_died(&'static self) {
        self.unhook();
        self.ai_let_go();
        self.end_play(DIED);
        if self.recording().is_some() {
            self.stop_recording();
        }
        self.env.take();
        for tab in self.tabs.borrow().iter() {
            drop_view(tab);
        }
        self.start_engine();
    }

    // ---- tabs ----

    fn tab(&self, id: usize) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| t.id == id).cloned()
    }

    fn active_tab(&self) -> Option<Rc<Tab>> {
        self.tab(self.active.get())
    }

    fn index(&self, id: usize) -> Option<usize> {
        self.tabs.borrow().iter().position(|t| t.id == id)
    }

    fn add_tab(&'static self, url: &str, activate: bool) -> Rc<Tab> {
        let id = self.next_id.replace(self.next_id.get() + 1);
        let tab = Rc::new(Tab {
            id,
            title: RefCell::default(),
            url: RefCell::new(url.into()),
            view: RefCell::default(),
            creating: Cell::new(false),
            closed: Cell::new(false),
            closing: Cell::new(false),
            tried: RefCell::default(),
            failed: Cell::new(false),
            loading: Cell::new(false),
            leaving: Cell::new(false),
            navigation: Cell::new(0),
            became_download: Cell::new(false),
            home: Cell::new(url == BLANK),
            automated: Cell::new(false),
            uses_media: Cell::new(false),
            dirty: Cell::new(false),
            downloads: RefCell::default(),
            idle_since: Cell::new(Instant::now()),
            return_to: Cell::new(Some(self.active.get())),
            remembered: RefCell::default(),
        });
        self.tabs.borrow_mut().push(tab.clone());
        let item = TCITEMW { mask: TCIF_TEXT, pszText: PWSTR(w!("New tab").as_ptr() as _), ..Default::default() };
        let index = self.tabs.borrow().len() - 1;
        self.send(self.tab_bar, TCM_INSERTITEMW, index, &item as *const _ as isize);
        self.layout();
        if activate {
            self.select(&tab);
        }
        tab
    }

    fn new_tab(&'static self, url: &str, activate: bool) {
        let tab = self.add_tab(url, activate);
        self.ensure_view(&tab, None);
    }

    /// Shows a tab. The caller creates its view if it needs one.
    fn select(&self, tab: &Rc<Tab>) {
        if let Some(old) = self.active_tab().filter(|o| o.id != tab.id) {
            old.idle_since.set(Instant::now());
            if let Some((c, _)) = old.view() {
                let _ = unsafe { c.SetIsVisible(false) };
            }
        }
        self.active.set(tab.id);
        if let Some(i) = self.index(tab.id) {
            self.send(self.tab_bar, TCM_SETCURSEL, i, 0);
        }
        if let Some((c, w)) = tab.view() {
            unsafe {
                if let Ok(w) = w.cast::<ICoreWebView2_19>() {
                    let _ = w.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
                }
                let _ = c.SetIsVisible(!tab.home.get()); // also wakes a sleeping page
            }
        }
        self.send(self.address, EM_SETMODIFY, 0, 0);
        self.hide_suggest();
        if tab.home.get() {
            self.refresh_home();
        }
        self.layout();
        self.refresh(tab);
        self.focus_content();
    }

    fn activate(&'static self, tab: &Rc<Tab>) {
        self.select(tab);
        self.ensure_view(tab, None);
    }

    fn activate_index(&'static self, index: usize) {
        let tab = {
            let tabs = self.tabs.borrow();
            if index == usize::MAX { tabs.last().cloned() } else { tabs.get(index).cloned() }
        };
        if let Some(tab) = tab {
            self.activate(&tab);
        }
    }

    /// Closes a tab after letting the page warn about unsaved work.
    fn request_close(&'static self, id: usize) {
        let Some(tab) = self.tab(id) else { return };
        let last = self.tabs.borrow().len() == 1;
        if (last || self.recording().is_some_and(|r| r.tab.id == id)) && !self.may_discard() {
            return;
        }
        if tab.downloading()
            && self.ask("A download from this tab is still running. Close it anyway?",
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES
        {
            return;
        }
        let blank = tab.url.borrow().as_str() == BLANK;
        let Some((_, web)) = tab.view().filter(|_| !blank && !(tab.asleep() && !tab.dirty.get())) else {
            return self.close_now(id);
        };
        if self.active.get() != id {
            tab.return_to.set(Some(self.active.get()));
            self.activate(&tab);
        }
        tab.closing.set(true);
        if unsafe { web.Navigate(&HSTRING::from(BLANK)) }.is_err() {
            self.close_now(id);
        }
    }

    fn close_now(&'static self, id: usize) {
        let (Some(tab), Some(index)) = (self.tab(id), self.index(id)) else { return };
        if self.tabs.borrow().len() == 1 {
            let _ = unsafe { DestroyWindow(self.hwnd) };
            return;
        }
        tab.closed.set(true);
        self.lab_tab_closed(id);
        if self.ai.on && tab.automated.get() {
            self.ai_let_go();
        }
        if self.recording().is_some_and(|r| r.tab.id == id) {
            self.end_recording();
            self.show_panel(View::List);
        }
        if tab.url.borrow().as_str() != BLANK {
            self.closed_urls.borrow_mut().push(tab.url.borrow().clone());
        }
        self.tabs.borrow_mut().remove(index);
        self.send(self.tab_bar, TCM_DELETEITEM, index, 0);
        if self.active.get() == id {
            self.set_fullscreen(false);
            let next = tab.return_to.get().and_then(|id| self.tab(id));
            let next = next.unwrap_or_else(|| {
                let tabs = self.tabs.borrow();
                tabs[index.min(tabs.len() - 1)].clone()
            });
            self.activate(&next);
        }
        drop_view(&tab);
        self.layout();
    }

    fn close_window(&'static self) {
        let tabs = self.tabs.borrow().clone();
        if let [only] = &tabs[..] {
            return self.request_close(only.id);
        }
        if !self.may_discard() {
            return;
        }
        let question = if tabs.iter().any(|t| t.downloading()) {
            format!("Close {} tabs and stop the running download? Unsaved work will be lost.", tabs.len())
        } else {
            format!("Close {} tabs? Unsaved work in them will be lost.", tabs.len())
        };
        if self.ask(&question, MB_YESNO | MB_ICONQUESTION) == IDYES {
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }

    /// Puts idle background tabs to sleep, and unloads the ones asleep for long.
    fn tick(&'static self) {
        let tabs = self.tabs.borrow().clone();
        for tab in tabs.into_iter().filter(|t| t.id != self.active.get()) {
            let Some((_, web)) = tab.view() else { continue };
            match policy::tab_action(tab.idle_since.get().elapsed(), tab.asleep(), tab.busy() || self.in_lab(tab.id), tab.dirty.get()) {
                TabAction::Keep => {}
                TabAction::Unload => drop_view(&tab),
                TabAction::Sleep => {
                    let t = tab.clone();
                    // Unknown counts as unsaved, so doubt never loses work.
                    let checked = ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
                        t.dirty.set(result.is_err() || json != "false");
                        if self.active.get() != t.id && let Some((_, w)) = t.view() {
                            unsafe {
                                w.cast::<ICoreWebView2_3>()?.TrySuspend(
                                    &TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))))?;
                                w.cast::<ICoreWebView2_19>()?
                                    .SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW)?;
                            }
                        }
                        Ok(())
                    }));
                    let _ = unsafe { web.ExecuteScript(&HSTRING::from(DIRTY_JS), &checked) };
                }
            }
        }
    }

    // ---- commands ----

    fn navigate(&'static self, tab: &Rc<Tab>, url: &str) {
        self.http_refused.borrow_mut().remove(policy::host_of(url));
        *tab.url.borrow_mut() = url.into();
        tab.tried.borrow_mut().clear();
        tab.failed.set(false);
        tab.loading.set(true);
        self.leave_home(tab, url);
        match tab.view() {
            Some((_, web)) => {
                if unsafe { web.Navigate(&HSTRING::from(url)) }.is_err() {
                    tab.loading.set(false);
                    tab.failed.set(true);
                    if self.ai.on && tab.automated.get() {
                        return; // the AI app is told
                    }
                    self.ask("That address is not valid.", MB_OK | MB_ICONWARNING);
                }
            }
            None => self.ensure_view(tab, None),
        }
    }

    /// Swaps the new-tab page for the web page.
    fn leave_home(&self, tab: &Rc<Tab>, url: &str) {
        if url == BLANK || !tab.home.replace(false) {
            return;
        }
        if self.active.get() == tab.id && let Some((c, _)) = tab.view() {
            let _ = unsafe { c.SetIsVisible(!IsIconic(self.hwnd).as_bool()) };
        }
        self.layout();
    }

    fn open_address(&'static self) {
        let url = policy::resolve_input(&self.label_of(ID_ADDRESS));
        if let (Some(url), Some(tab)) = (url, self.active_tab()) {
            self.send(self.address, EM_SETMODIFY, 0, 0);
            self.hide_suggest();
            self.navigate(&tab, &url);
            self.record_command(&tab, Action::Go(url));
            self.focus_page();
        }
    }

    /// Queues the shortcut for this key, if it is one.
    fn shortcut(&self, vk: u32) -> bool {
        let down = |k: VIRTUAL_KEY| (unsafe { GetKeyState(k.0 as i32) } < 0) as isize;
        let mods = down(VK_CONTROL) | down(VK_SHIFT) << 1 | down(VK_MENU) << 2;
        let found = command(vk as usize, mods);
        if matches!(found, Some(Command::Inspect | Command::Console)) && self.passing_key.replace(false) {
            return false;
        }
        let found = found.is_some();
        if found {
            self.post(MSG_KEY, vk as usize, mods);
        }
        found
    }

    fn run(&'static self, command: Command) {
        let Some(tab) = self.active_tab() else { return };
        let view = tab.view();
        let count = self.tabs.borrow().len();
        let index = self.index(tab.id).unwrap_or(0);
        unsafe {
            match command {
                Command::NewTab => self.new_tab(BLANK, true),
                Command::CloseTab => self.request_close(tab.id),
                Command::ReopenTab => {
                    let url = self.closed_urls.borrow_mut().pop();
                    if let Some(url) = url {
                        self.new_tab(&url, true);
                    }
                }
                Command::NextTab => self.activate_index((index + 1) % count),
                Command::PrevTab => self.activate_index((index + count - 1) % count),
                Command::GoToTab(i) => self.activate_index(i),
                Command::Address => self.focus_address(),
                Command::SwitchPane => if self.address_focused.get() { self.focus_page() } else { self.focus_address() },
                Command::Back => if let Some((_, w)) = view && w.GoBack().is_ok() { self.record_command(&tab, Action::Back) },
                Command::Forward => if let Some((_, w)) = view && w.GoForward().is_ok() { self.record_command(&tab, Action::Forward) },
                Command::Reload => if let Some((_, w)) = view && w.Reload().is_ok() { self.record_command(&tab, Action::Reload) },
                Command::NewWindow | Command::PrivateWindow => {
                    let args: &[&str] = if command == Command::PrivateWindow { &["--private"] } else { &[] };
                    self.open_window(args);
                }
                Command::Downloads => if let Some(w) = view.and_then(|(_, w)| w.cast::<ICoreWebView2_9>().ok()) {
                    let _ = w.OpenDefaultDownloadDialog();
                },
                Command::ClearData => self.clear_data(view),
                Command::Fullscreen => self.set_fullscreen(self.fullscreen.get().is_none()),
                Command::Macros => self.toggle_panel(),
                Command::Record => if self.auto.borrow().is_some() { self.stop_automation() } else if self.panel.view.get() != View::Edit { self.start_recording() },
                Command::Menu => self.show_menu(),
                Command::DevTools => if let Some((_, w)) = view && !tab.home.get() { let _ = w.OpenDevToolsWindow(); },
                Command::Inspect => self.engine_key(0x43),
                Command::Console => self.engine_key(0x4A),
                Command::Lab => self.toggle_lab(),
                Command::ConnectAi => self.connect_ai(),
            }
        }
    }

    fn clear_data(&'static self, view: Option<Page>) {
        let question = "Delete all cookies, cache, history and site data? You will be signed out of websites. \
            This cannot be undone.";
        let Some((_, web)) = view else { return };
        if self.ask(question, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
            return;
        }
        let failed = |e: Error| { self.ask(&format!("Browsing data was not deleted.\n\n{e}"), MB_OK | MB_ICONERROR); };
        let done = ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
            match result {
                // A private or AI window deletes only its own data.
                Ok(()) => match if self.private || self.ai.on { Ok(()) } else { self.forget_all() } {
                    Ok(()) => { self.ask("Browsing data was deleted.", MB_OK | MB_ICONINFORMATION); }
                    Err(e) => { self.ask(&format!("The visited pages were not deleted.\n\n{e}"), MB_OK | MB_ICONERROR); }
                },
                Err(e) => failed(e),
            }
            Ok(())
        }));
        let start = || unsafe { web.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile2>()?.ClearBrowsingDataAll(&done) };
        if let Err(e) = start() {
            failed(e);
        }
    }

    fn connect_ai(&self) {
        let exe = std::env::current_exe().unwrap_or_default();
        let exe = exe.display();
        self.ask(&format!("Claude, Codex and other apps that support MCP can use a Skiff window of their own. You can watch it, pause it and \
            take over. It does not have the sign-ins of this window.\n\nRun one of these once in a terminal. Ctrl+C copies this text.\n\n\
            Claude Code:\nclaude mcp add --scope user skiff -- \"{exe}\" --mcp\n\n\
            Codex:\ncodex mcp add skiff -- \"{exe}\" --mcp"), MB_OK);
    }

    fn open_window(&self, args: &[&str]) {
        let opened = std::env::current_exe().and_then(|exe| {
            // An AI app would otherwise wait for the new window, which would hold on to its connection.
            let none = std::process::Stdio::null;
            std::process::Command::new(exe).args(args).stdin(none()).stdout(none()).stderr(none()).spawn()
        });
        if let Err(e) = opened {
            self.ask(&format!("Could not open a new window.\n\n{e}"), MB_OK | MB_ICONERROR);
        }
    }

    // ---- window ----

    fn post(&self, msg: u32, w: usize, l: isize) {
        let _ = unsafe { PostMessageW(Some(self.hwnd), msg, WPARAM(w), LPARAM(l)) };
    }

    fn send(&self, to: HWND, msg: u32, w: usize, l: isize) -> isize {
        unsafe { SendMessageW(to, msg, Some(WPARAM(w)), Some(LPARAM(l))).0 }
    }

    fn ask(&self, question: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
        if self.unattended {
            return IDCANCEL; // nobody is there to answer
        }
        unsafe { MessageBoxW(Some(self.hwnd), &HSTRING::from(question), &HSTRING::from(NAME), style) }
    }

    /// An AI app works here while the person uses another window, which must keep the keyboard.
    fn behind_for_ai(&self) -> bool {
        self.ai.on && unsafe { GetForegroundWindow() } != self.hwnd
    }

    fn focus_address(&self) {
        if self.unattended || self.behind_for_ai() {
            return;
        }
        self.address_focused.set(true);
        let _ = unsafe { SetFocus(Some(self.address)) };
        self.send(self.address, EM_SETSEL, 0, -1);
    }

    fn focus_page(&self) {
        if self.unattended || self.behind_for_ai() {
            return;
        }
        self.address_focused.set(false);
        if let Some((c, _)) = self.active_tab().and_then(|t| t.view()) {
            let _ = unsafe { c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
        } else {
            let _ = unsafe { SetFocus(Some(self.hwnd)) };
        }
    }

    /// Address bar on an empty tab, the page otherwise.
    fn focus_content(&self) {
        let blank = self.active_tab().is_none_or(|t| t.url.borrow().as_str() == BLANK);
        if blank { self.focus_address() } else { self.focus_page() }
    }

    /// Updates everything on screen that describes this tab.
    fn refresh(&self, tab: &Rc<Tab>) {
        let title = display_title(tab);
        if let Some(i) = self.index(tab.id) {
            // The control's own text is what screen readers read.
            let text = HSTRING::from(&title);
            let item = TCITEMW { mask: TCIF_TEXT, pszText: PWSTR(text.as_ptr() as _), ..Default::default() };
            self.send(self.tab_bar, TCM_SETITEMW, i, &item as *const _ as isize);
        }
        let _ = unsafe { InvalidateRect(Some(self.tab_bar), None, false) };
        if self.active.get() != tab.id {
            return;
        }
        let url = tab.url.borrow().clone();
        let secure = if tab.failed.get() { "" }
            else if url.starts_with("https://") { "HTTPS" }
            else if url.starts_with("http://") { "Not secure" }
            else { "" };
        let suffix = if self.private { " (Private)" } else { "" };
        let nav = |f: &dyn Fn(&ICoreWebView2, *mut BOOL) -> Result<()>| tab.view().is_some_and(|(_, w)| flag(|p| f(&w, p)));
        unsafe {
            if self.secure.replace(secure) != secure {
                self.set_label(ID_SECURE, secure);
                self.layout();
            }
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(format!("{title} - {NAME}{suffix}")));
            // Leave the text alone while the user is typing in it.
            if self.send(self.address, EM_GETMODIFY, 0, 0) == 0 {
                self.set_label(ID_ADDRESS, if url == BLANK { "" } else { &url });
            }
            let _ = EnableWindow(self.ctl(ID_BACK), nav(&|w, p| w.CanGoBack(p)));
            let _ = EnableWindow(self.ctl(ID_FORWARD), nav(&|w, p| w.CanGoForward(p)));
        }
    }

    /// The controls of this window, without the web pages.
    fn controls(&self) -> Vec<(usize, HWND)> {
        (ID_TABS..=tools::RESULTS).map(|id| (id, self.ctl(id))).filter(|(_, c)| !c.is_invalid()).collect()
    }

    fn set_font(&self) {
        let fonts = ui::Fonts::load(unsafe { GetDpiForWindow(self.hwnd) });
        for (id, c) in self.controls() {
            let font = match id { panel::TITLE | panel::HOME_TITLE => fonts.title, tools::CSS | tools::JS => fonts.code, _ => fonts.text };
            self.send(c, WM_SETFONT, font.0 as usize, 1);
            if panel::LISTS.contains(&id) {
                self.send(c, LB_SETITEMHEIGHT, 0, self.row_height(id) as isize);
            }
        }
        self.fonts.replace(fonts).free();
    }

    fn apply_theme(&self) {
        let theme = ui::Theme::load(self.private);
        self.theme.replace(theme).free();
        theme.apply(self.hwnd);
        theme.apply_control(self.tips, false);
        for (id, c) in self.controls() {
            // Buttons and tabs are drawn here, the rest follows the system theme.
            if ![ID_TABS].contains(&id) {
                theme.apply_control(c, panel::COMBOS.contains(&id));
            }
        }
        let _ = unsafe { RedrawWindow(Some(self.hwnd), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_FRAME) };
    }

    fn px(&self, v: i32) -> i32 {
        v * unsafe { GetDpiForWindow(self.hwnd) } as i32 / 96
    }

    /// Width of the minimise, maximise and close buttons together.
    fn caption_width(&self) -> i32 {
        self.px(46) * 3
    }

    fn layout(&self) {
        let mut area = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut area) };
        if area.right == 0 {
            return; // minimised
        }
        let px = |v| self.px(v);
        let mut shown = vec![];
        let page = self.page_area(area);
        if self.fullscreen.get().is_none() {
            let strip = area.right - self.caption_width() - px(8 + 36 + 48); // leaves room to drag the window
            let count = self.tabs.borrow().len().max(1) as i32;
            let width = ((strip - px(4)) / count).clamp(px(70), px(230));
            self.send(self.tab_bar, TCM_SETITEMSIZE, 0, (width | px(32) << 16) as isize);
            let tabs = (width * count + px(4)).min(strip);
            let at = |x, y, w: i32, h| RECT { left: x, top: y, right: x + w.max(0), bottom: y + h };
            shown.push((ID_TABS, at(px(8), px(6), tabs, px(34))));
            shown.push((ID_NEW, at(px(8) + tabs, px(6), px(32), px(30))));
            let (y, h) = (px(46), px(32));
            let mut x = px(8);
            for id in [ID_BACK, ID_FORWARD, ID_RELOAD] {
                shown.push((id, at(x, y, px(36), h)));
                x += px(38);
            }
            let mut right = area.right - px(8);
            for id in [ID_MENU, ID_DOWNLOADS, ID_REC] {
                right -= px(36);
                shown.push((id, at(right, y, px(36), h)));
                right -= px(2);
            }
            let pill = self.pill(area);
            let secure = match self.secure.get() { "" => 0, "HTTPS" => px(26), _ => px(100) };
            x = pill.left + px(8);
            if secure > 0 {
                shown.push((ID_SECURE, at(x, pill.top + px(4), secure, h - px(8))));
                x += secure;
            }
            shown.push((ID_ADDRESS, at(x + px(4), pill.top + px(7), pill.right - px(12) - x, h - px(12))));
            shown.extend(self.panel_layout(RECT { left: page.right, right: area.right, ..page }));
            // Text fields sit inside the frame that `field_frame` draws around them.
            for (_, r) in shown.iter_mut().filter(|(id, _)| panel::FIELDS.contains(id)) {
                *r = RECT { left: r.left + px(8), top: r.top + px(6), right: r.right - px(8), bottom: r.bottom - px(5) };
            }
        }
        let tab = self.active_tab();
        if tab.as_ref().is_some_and(|t| t.home.get()) {
            shown.extend(self.home_layout(page));
        }
        for (id, c) in self.controls() {
            unsafe {
                match shown.iter().find(|(i, _)| *i == id) {
                    Some((_, r)) => {
                        let _ = MoveWindow(c, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
                        if !IsWindowVisible(c).as_bool() {
                            let _ = ShowWindow(c, SW_SHOWNA);
                        }
                    }
                    None => { let _ = ShowWindow(c, SW_HIDE); }
                }
            }
        }
        if let Some((c, _)) = tab.and_then(|t| t.view()) {
            let _ = unsafe { c.SetBounds(page) };
        }
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn page_area(&self, area: RECT) -> RECT {
        if self.fullscreen.get().is_some() {
            return area;
        }
        let width = match self.panel.view.get() { View::Hidden => 0, View::Lab => panel::LAB_WIDTH, _ => panel::WIDTH };
        let panel = self.px(width).min(area.right * 2 / 3);
        RECT { top: self.px(40 + 44) + 1, right: area.right - panel, ..area }
    }

    /// The rounded box around the address.
    fn pill(&self, area: RECT) -> RECT {
        RECT { left: self.px(8 + 38 * 3 + 6), top: self.px(46), right: area.right - self.px(8 + 38 * 3 + 6), bottom: self.px(46 + 32) }
    }

    pub fn set_fullscreen(&self, on: bool) {
        if on == self.fullscreen.get().is_some() {
            return;
        }
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
            let frame = WS_OVERLAPPEDWINDOW.0 as isize;
            if on {
                let mut old = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(self.hwnd, &mut old);
                let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor);
                let m = monitor.rcMonitor;
                self.fullscreen.set(Some(old));
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, style & !frame);
                let _ = SetWindowPos(self.hwnd, None, m.left, m.top, m.right - m.left, m.bottom - m.top, SWP_NOZORDER | SWP_FRAMECHANGED);
            } else if let Some(old) = self.fullscreen.take() {
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, style | frame);
                let _ = SetWindowPlacement(self.hwnd, &old);
                let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED);
            }
        }
        self.layout();
    }

    /// Tab under the mouse, and whether the mouse is on its close mark.
    fn hit_tab(&self, at: LPARAM) -> Option<(usize, bool)> {
        let pt = POINT { x: at.0 as i16 as i32, y: (at.0 >> 16) as i16 as i32 };
        let info = TCHITTESTINFO { pt, ..Default::default() };
        let index = self.send(self.tab_bar, TCM_HITTEST, 0, &info as *const _ as isize);
        let mut rect = RECT::default();
        if index < 0 || self.send(self.tab_bar, TCM_GETITEMRECT, index as usize, &mut rect as *mut _ as isize) == 0 {
            return None;
        }
        let id = self.tabs.borrow().get(index as usize)?.id;
        Some((id, pt.x >= rect.right - self.px(30)))
    }

    /// Shortcuts and tab clicks that the standard controls do not handle.
    fn pre_translate(&'static self, msg: &MSG) -> bool {
        if self.suggest_input(msg) {
            return true;
        }
        match msg.message {
            // These fields would keep Tab for themselves, and take Escape for closing the window.
            WM_KEYDOWN if [tools::CSS, tools::JS].map(|id| self.ctl(id)).contains(&msg.hwnd)
                && [VK_TAB, VK_ESCAPE].contains(&VIRTUAL_KEY(msg.wParam.0 as u16)) && unsafe { GetKeyState(VK_CONTROL.0 as i32) } >= 0 =>
            {
                if msg.wParam.0 as u16 == VK_TAB.0 {
                    let back = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    let _ = unsafe { GetNextDlgTabItem(self.hwnd, Some(msg.hwnd), back).and_then(|c| SetFocus(Some(c))) };
                }
                true
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => self.shortcut(msg.wParam.0 as u32),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if msg.hwnd == self.tab_bar => self.hit_tab(msg.lParam).is_some_and(|h| h.1),
            WM_LBUTTONUP | WM_MBUTTONUP if msg.hwnd == self.tab_bar => match self.hit_tab(msg.lParam) {
                Some((id, on_close)) if on_close || msg.message == WM_MBUTTONUP => {
                    self.request_close(id);
                    true
                }
                _ => false,
            },
            WM_LBUTTONUP if msg.hwnd == self.ctl(panel::HOME) => {
                if self.send(msg.hwnd, LB_ITEMFROMPOINT, 0, msg.lParam.0) >> 16 == 0 {
                    self.post(MSG_HOME, 0, 0);
                }
                false
            }
            _ => false,
        }
    }

    fn redraw_caption(&self) {
        let mut r = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
        let r = RECT { left: r.right - self.caption_width(), bottom: self.px(40), ..r };
        let _ = unsafe { InvalidateRect(Some(self.hwnd), Some(&r), false) };
    }

    // ---- drawing ----

    fn draw_window(&self, dc: HDC, area: RECT) {
        let (t, f, px) = (self.theme.get(), self.fonts.get(), |v| self.px(v));
        ui::fill(dc, &area, t.bar);
        if self.fullscreen.get().is_some() {
            return;
        }
        ui::fill(dc, &RECT { bottom: px(40), ..area }, t.strip);
        let page = self.page_area(area);
        ui::fill(dc, &RECT { top: page.top - 1, bottom: page.top, ..area }, t.line);
        if page.right < area.right {
            ui::fill(dc, &RECT { left: page.right, right: page.right + 1, ..page }, t.line);
        }
        let focused = unsafe { GetFocus() };
        let ring = |id| if focused == self.ctl(id) { (t.accent, px(2)) } else { (t.line, 1) };
        ui::rounded(dc, &self.pill(area), px(16), t.field, Some(ring(ID_ADDRESS)));
        for id in panel::FIELDS {
            if let Some(r) = self.field_frame(id) {
                ui::rounded(dc, &r, px(5), t.field, Some(ring(id)));
            }
        }
        let zoomed = unsafe { IsZoomed(self.hwnd) }.as_bool();
        for (i, (hit, glyph)) in [(HTMINBUTTON, "\u{E921}"), (HTMAXBUTTON, if zoomed { "\u{E923}" } else { "\u{E922}" }), (HTCLOSE, "\u{E8BB}")].into_iter().enumerate() {
            let left = area.right - self.caption_width() + px(46) * i as i32;
            let r = RECT { left, top: 0, right: left + px(46), bottom: px(34) };
            let hot = self.hot_caption.get() == hit;
            if hot {
                ui::fill(dc, &r, if hit == HTCLOSE { COLORREF(0x1C2BC4) } else { t.hover });
            }
            ui::label(dc, f.small_icon, glyph, r, if hot && hit == HTCLOSE { COLORREF(0xFFFFFF) } else { t.text }, ui::MIDDLE);
        }
    }

    /// Box drawn around a text field of the panel.
    fn field_frame(&self, id: usize) -> Option<RECT> {
        let c = self.ctl(id);
        if !unsafe { IsWindowVisible(c) }.as_bool() {
            return None;
        }
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(c, &mut r) };
        unsafe { MapWindowPoints(None, Some(self.hwnd), std::slice::from_raw_parts_mut(&mut r as *mut _ as *mut POINT, 2)) };
        Some(RECT { left: r.left - self.px(8), top: r.top - self.px(6), right: r.right + self.px(8), bottom: r.bottom + self.px(5) })
    }

    fn draw_tabs(&self, dc: HDC, area: RECT) {
        let (t, f, px) = (self.theme.get(), self.fonts.get(), |v| self.px(v));
        ui::fill(dc, &area, t.strip);
        for (i, tab) in self.tabs.borrow().iter().enumerate() {
            let mut r = RECT::default();
            self.send(self.tab_bar, TCM_GETITEMRECT, i, &mut r as *mut _ as isize);
            r.right -= px(2);
            let active = tab.id == self.active.get();
            let hot = self.hot_tab.get().filter(|h| h.0 == tab.id);
            if active || hot.is_some() {
                // The box runs past the bottom so that only the top corners look round.
                let shape = RECT { bottom: r.bottom + px(12), ..r };
                let outline = (t.contrast && active).then_some((t.accent, px(2)));
                ui::rounded(dc, &shape, px(8), if active { t.bar } else { blend(t.strip, t.bar) }, outline);
            }
            let close = RECT { left: r.right - px(28), top: r.top + px(5), right: r.right - px(6), bottom: r.top + px(27) };
            let show_close = active || hot.is_some();
            let mut title = RECT { left: r.left + px(12), right: if show_close { close.left - px(4) } else { r.right - px(8) }, ..r };
            if tab.automated.get() {
                let y = (r.top + r.bottom) / 2;
                ui::rounded(dc, &RECT { left: title.left, top: y - px(5), right: title.left + px(10), bottom: y + px(5) }, px(5), t.warn, None);
                title.left += px(16);
            }
            ui::label(dc, f.text, &display_title(tab), title, if active { t.text } else { blend(t.text, t.dim) }, ui::LINE);
            if show_close {
                if hot.is_some_and(|h| h.1) {
                    ui::rounded(dc, &close, px(4), t.line, None);
                }
                ui::label(dc, f.small_icon, "\u{E711}", close, t.text, ui::MIDDLE);
            }
        }
    }

    fn draw_button(&self, n: &NMCUSTOMDRAW) {
        let (t, f, px, id) = (self.theme.get(), self.fonts.get(), |v| self.px(v), n.hdr.idFrom);
        let has = |s: NMCUSTOMDRAW_DRAW_STATE_FLAGS| n.uItemState.0 & s.0 != 0;
        let off = has(CDIS_DISABLED);
        let recording = self.recording().is_some();
        let glyph = match id {
            ID_BACK => "\u{E72B}",
            ID_FORWARD => "\u{E72A}",
            ID_RELOAD => "\u{E72C}",
            ID_NEW => "\u{E710}",
            ID_DOWNLOADS => "\u{E896}",
            ID_MENU => "\u{E712}",
            ID_REC => if recording { "\u{E71A}" } else { "\u{E7C8}" },
            panel::CLOSE => "\u{E711}",
            _ => "",
        };
        let day = (panel::DAY..panel::DAY + 7).contains(&id);
        let chosen = id == panel::PRIMARY || (day && self.send(n.hdr.hwndFrom, BM_GETCHECK, 0, 0) == 1);
        let behind = if id == ID_NEW { t.strip } else { t.bar };
        let lit = has(CDIS_HOT) || has(CDIS_SELECTED);
        let line = (t.line, 1);
        let (back, front, line) = if chosen && !off {
            (if lit { blend(t.accent, t.text) } else { t.accent }, t.on_accent, None)
        } else if glyph.is_empty() {
            (if lit { t.hover } else { t.bar }, t.text, Some(line))
        } else {
            (if lit { blend(t.hover, t.line) } else { behind }, if id == ID_REC { t.warn } else { t.text }, None)
        };
        let front = if off { blend(t.dim, behind) } else { front };
        let focus = has(CDIS_FOCUS) && self.send(n.hdr.hwndFrom, WM_QUERYUISTATE, 0, 0) as u32 & UISF_HIDEFOCUS == 0;
        let line = if focus || (t.contrast && lit) { Some((if chosen { t.text } else { t.accent }, px(2))) } else { line };
        ui::fill(n.hdc, &n.rc, behind);
        ui::rounded(n.hdc, &n.rc, px(6), back, line);
        if glyph.is_empty() {
            let name = self.label_of(id);
            ui::label(n.hdc, f.text, if day { &name[..2] } else { &name }, n.rc, front, ui::MIDDLE);
        } else {
            ui::label(n.hdc, f.icon, glyph, n.rc, front, ui::MIDDLE);
        }
    }

    fn draw_secure(&self, item: &DRAWITEMSTRUCT) {
        let (t, f, r) = (self.theme.get(), self.fonts.get(), item.rcItem);
        ui::fill(item.hDC, &r, t.field);
        let icon = RECT { right: r.left + self.px(22), ..r };
        match self.secure.get() {
            "HTTPS" => ui::label(item.hDC, f.icon, "\u{E72E}", icon, t.dim, ui::MIDDLE),
            "" => {}
            s => {
                ui::label(item.hDC, f.icon, "\u{E7BA}", icon, t.warn, ui::MIDDLE);
                ui::label(item.hDC, f.text, s, RECT { left: icon.right + self.px(4), ..r }, t.warn, ui::LINE);
            }
        }
    }

    // ---- menu ----

    fn show_menu(&'static self) {
        use Command::*;
        let recording = self.auto.borrow().is_some();
        let page = self.active_tab().is_some_and(|t| !t.home.get());
        let items = [
            Some(("New tab\tCtrl+T", NewTab, true)), Some(("New window\tCtrl+N", NewWindow, true)),
            Some(("New private window\tCtrl+Shift+N", PrivateWindow, true)), None,
            Some(("Macros\tCtrl+Shift+M", Macros, true)),
            Some((if recording { "Stop macro" } else { "Record a macro" }, Record, true)), None,
            Some(("Downloads\tCtrl+J", Downloads, true)), Some(("Delete browsing data…\tCtrl+Shift+Del", ClearData, true)),
            Some(("Full screen\tF11", Fullscreen, true)), None,
            Some(("Developer tools\tF12", DevTools, page)), Some(("Inspect an element\tCtrl+Shift+C", Inspect, page)),
            Some(("Console\tCtrl+Shift+J", Console, page)), Some(("Lab\tCtrl+Shift+L", Lab, true)), None,
            Some(("Connect an AI app…", ConnectAi, true)),
        ];
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (i, item) in items.iter().enumerate() {
                let _ = match item {
                    Some((text, _, on)) => AppendMenuW(menu, if *on { MF_STRING } else { MF_GRAYED }, i + 1, &HSTRING::from(*text)),
                    None => AppendMenuW(menu, MF_SEPARATOR, 0, None),
                };
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(self.ctl(ID_MENU), &mut r);
            let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTALIGN, r.right, r.bottom + self.px(4), None, self.hwnd, None).0;
            let _ = DestroyMenu(menu);
            id
        };
        if let Some(Some((_, command, _))) = (chosen as usize).checked_sub(1).and_then(|i| items.get(i)) {
            self.run(*command);
        }
    }

    /// Inspect and Console exist only as keys inside the engine, so press them there.
    fn engine_key(&'static self, vk: u16) {
        let Some(tab) = self.active_tab() else { return };
        if tab.home.get() || unsafe { GetForegroundWindow() } != self.hwnd {
            return;
        }
        self.focus_page();
        self.passing_key.set(true);
        let held = |k: VIRTUAL_KEY| unsafe { GetAsyncKeyState(k.0 as i32) } < 0;
        let mut keys = vec![];
        let mut key = |vk: u16, up: bool| keys.push(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT {
            wVk: VIRTUAL_KEY(vk), dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } } });
        let mods: Vec<_> = [VK_CONTROL, VK_SHIFT].into_iter().filter(|k| !held(*k)).collect();
        for k in &mods { key(k.0, false) }
        key(vk, false);
        key(vk, true);
        for k in &mods { key(k.0, true) }
        unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
    }
}

fn blend(a: COLORREF, b: COLORREF) -> COLORREF {
    COLORREF(((a.0 & 0xFEFEFE) >> 1) + ((b.0 & 0xFEFEFE) >> 1))
}

/// Paints the tabs and follows the mouse over them. The control keeps doing the rest.
extern "system" fn tab_bar_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    let Some(app) = APP.with(|a| a.get().copied()) else { return unsafe { DefSubclassProc(hwnd, msg, w, l) } };
    let hover = |now| if app.hot_tab.replace(now) != now {
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    };
    match msg {
        WM_PAINT => {
            ui::paint(hwnd, |dc, area| app.draw_tabs(dc, area));
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            hover(app.hit_tab(l));
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = unsafe { TrackMouseEvent(&mut track) };
        }
        WM_MOUSELEAVE => hover(None),
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

fn command(vk: usize, mods: isize) -> Option<Command> {
    policy::command_for(vk as u32, mods & 1 != 0, mods & 2 != 0, mods & 4 != 0)
}

fn display_title(tab: &Tab) -> String {
    let url = tab.url.borrow();
    match tab.title.borrow().as_str() {
        _ if url.as_str() == BLANK => "New tab".into(),
        "" => url.clone(),
        title => title.into(),
    }
}

/// Frees a tab's page. The tab itself stays and can load again.
fn drop_view(tab: &Tab) {
    tab.creating.set(false);
    if let Some((controller, _)) = tab.view.take() {
        let _ = unsafe { controller.Close() };
    }
    tab.downloads.borrow_mut().clear();
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, msg, w, l) };
    let Some(app) = APP.with(|a| a.get().copied()) else { return default() };
    let page = || app.active_tab().and_then(|t| t.view().map(|v| (t, v.0)));
    match msg {
        WM_SIZE => {
            app.hide_suggest();
            if let Some((t, c)) = page() {
                let _ = unsafe { c.SetIsVisible(w.0 as u32 != SIZE_MINIMIZED && !t.home.get()) };
            }
            app.layout();
        }
        WM_MOVE => {
            app.hide_suggest();
            if let Some((_, c)) = page() {
                let _ = unsafe { c.NotifyParentWindowPositionChanged() };
            }
        }
        WM_DPICHANGED => {
            let r = unsafe { *(l.0 as *const RECT) };
            app.set_font();
            let _ = unsafe { SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            app.layout();
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
            let _ = unsafe { SetTimer(Some(hwnd), TIMER_THEME, 100, None) }; // these come in bursts
            return default();
        }
        // The title bar is part of the window: tabs sit in it, and its buttons are drawn here.
        WM_NCCALCSIZE if w.0 == 1 && app.fullscreen.get().is_none() => {
            let rect = l.0 as *mut RECT;
            let top = unsafe { (*rect).top };
            let result = default();
            unsafe {
                (*rect).top = top;
                if IsZoomed(hwnd).as_bool() {
                    let dpi = GetDpiForWindow(hwnd);
                    (*rect).top += GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                }
            }
            return result;
        }
        WM_NCHITTEST if app.fullscreen.get().is_none() => {
            let hit = default();
            if hit.0 as u32 != HTCLIENT {
                return hit;
            }
            let mut p = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
            let mut area = RECT::default();
            unsafe {
                let _ = ScreenToClient(hwnd, &mut p);
                let _ = GetClientRect(hwnd, &mut area);
            }
            let from_right = area.right - p.x;
            let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
            return LRESULT(if p.y < app.px(5) && !zoomed && from_right > app.caption_width() { HTTOP }
                else if p.y < app.px(34) && from_right <= app.caption_width() {
                    [HTCLOSE, HTMAXBUTTON, HTMINBUTTON][((from_right - 1).max(0) / app.px(46)).min(2) as usize]
                }
                else if p.y < app.px(40) { HTCAPTION }
                else { HTCLIENT } as isize);
        }
        WM_NCMOUSEMOVE | WM_NCMOUSELEAVE => {
            let hot = if msg == WM_NCMOUSEMOVE && [HTMINBUTTON, HTMAXBUTTON, HTCLOSE].contains(&(w.0 as u32)) { w.0 as u32 } else { 0 };
            if app.hot_caption.replace(hot) != hot {
                app.redraw_caption();
            }
            if msg == WM_NCMOUSEMOVE {
                let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = unsafe { TrackMouseEvent(&mut track) };
            }
            return default();
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if [HTMINBUTTON, HTMAXBUTTON, HTCLOSE].contains(&(w.0 as u32)) => app.pressed_caption.set(w.0 as u32),
        WM_NCLBUTTONUP if [HTMINBUTTON, HTMAXBUTTON, HTCLOSE].contains(&(w.0 as u32)) => {
            if app.pressed_caption.replace(0) == w.0 as u32 {
                let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
                let command = match w.0 as u32 { HTMINBUTTON => SC_MINIMIZE, HTCLOSE => SC_CLOSE, _ if zoomed => SC_RESTORE, _ => SC_MAXIMIZE };
                app.post(WM_SYSCOMMAND, command as usize, 0);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => ui::paint(hwnd, |dc, area| app.draw_window(dc, area)),
        WM_ACTIVATE => {
            if w.0 & 0xFFFF == 0 {
                let focus = unsafe { GetFocus() };
                let ours = unsafe { IsChild(hwnd, focus) }.as_bool() && app.controls().iter().any(|(_, c)| *c == focus || unsafe { GetParent(focus) } == Ok(*c));
                app.last_focus.set(if ours { focus } else { HWND::default() });
            } else if app.panel.view.get() == View::List {
                app.refresh_panel(); // a scheduled run may have finished meanwhile
            }
            return default();
        }
        WM_SETFOCUS => {
            let last = app.last_focus.take();
            if !last.is_invalid() && unsafe { IsWindowVisible(last) }.as_bool() {
                let _ = unsafe { SetFocus(Some(last)) };
            } else if app.address_focused.get() {
                let _ = unsafe { SetFocus(Some(app.address)) };
            } else if page().is_some() {
                app.focus_page();
            }
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            let t = app.theme.get();
            let (dc, id) = (HDC(w.0 as _), unsafe { GetDlgCtrlID(HWND(l.0 as _)) } as usize);
            let field = msg == WM_CTLCOLOREDIT || (msg == WM_CTLCOLORLISTBOX && !panel::LISTS.contains(&id));
            let quiet = msg == WM_CTLCOLORSTATIC && id != panel::TITLE && id != panel::HOME_TITLE && !(id == panel::STATUS && app.ai.asking());
            unsafe {
                SetTextColor(dc, if quiet { t.dim } else { t.text });
                SetBkColor(dc, if field { t.field } else { t.bar });
            }
            return LRESULT(if field { t.field_brush } else { t.bar_brush }.0 as isize);
        }
        WM_DRAWITEM => {
            let item = unsafe { &*(l.0 as *const DRAWITEMSTRUCT) };
            if app.is_suggest(item.hwndItem) {
                app.draw_suggest(item);
                return LRESULT(1);
            }
            match item.CtlID as usize {
                ID_SECURE => app.draw_secure(item),
                id if panel::LISTS.contains(&id) => app.draw_row(item),
                _ => return default(),
            }
            return LRESULT(1);
        }
        WM_NOTIFY => {
            let n = unsafe { &*(l.0 as *const NMHDR) };
            if n.hwndFrom == app.tab_bar && n.code == TCN_SELCHANGE {
                app.activate_index(app.send(app.tab_bar, TCM_GETCURSEL, 0, 0) as usize);
            } else if n.code == NM_CUSTOMDRAW && n.hwndFrom != app.tips {
                let n = unsafe { &*(l.0 as *const NMCUSTOMDRAW) };
                if n.dwDrawStage == CDDS_PREPAINT {
                    app.draw_button(n);
                    return LRESULT(CDRF_SKIPDEFAULT as isize);
                }
            } else if n.code == TTN_GETDISPINFOW {
                let tip = unsafe { &mut *(l.0 as *mut NMTTDISPINFOW) };
                let title = app.tabs.borrow().get(tip.hdr.idFrom).map_or(String::new(), |t| display_title(t));
                let end = tip.szText.len() - 1;
                for (to, from) in tip.szText[..end].iter_mut().zip(title.encode_utf16().chain([0])) { *to = from }
            }
        }
        WM_COMMAND => match (w.0 & 0xFFFF, (w.0 >> 16) as u32) {
            (1, _) => match unsafe { GetFocus() } {
                f if f == app.address => app.open_address(),
                f if f == app.ctl(panel::HOME) => app.open_home_row(),
                f if f == app.ctl(panel::LIST) => app.panel_command(panel::RUN),
                f if f == app.ctl(tools::RESULTS) => app.open_row(),
                f if app.send(f, WM_GETDLGCODE, 0, 0) as u32 & DLGC_BUTTON != 0 => { app.send(f, BM_CLICK, 0, 0); }
                _ => {}
            },
            (2, _) => if unsafe { GetFocus() } == app.address {
                app.send(app.address, EM_SETMODIFY, 0, 0);
                if let Some(tab) = app.active_tab() {
                    app.refresh(&tab);
                }
                app.focus_page();
            },
            (id, code @ (EN_SETFOCUS | EN_KILLFOCUS)) if id == ID_ADDRESS || panel::FIELDS.contains(&id) => {
                if w.0 & 0xFFFF == ID_ADDRESS && code == EN_SETFOCUS {
                    app.address_focused.set(true);
                }
                if id == ID_ADDRESS && code == EN_KILLFOCUS {
                    app.hide_suggest();
                }
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            (ID_ADDRESS, EN_CHANGE) => app.address_changed(),
            (panel::STEP, EN_CHANGE) => app.step_renamed(),
            (panel::STEPS, LBN_SELCHANGE) => app.step_selected(),
            (panel::LIST, LBN_DBLCLK) => app.panel_command(panel::EDIT),
            (panel::REPEAT, CBN_SELCHANGE) => app.layout(),
            (id @ (tools::CSS | tools::JS), EN_CHANGE) => app.code_changed(id),
            (tools::TOOL, CBN_SELCHANGE) => app.tool_changed(),
            (tools::RESULTS, LBN_DBLCLK) => app.open_row(),
            (ID_NEW, BN_CLICKED) => app.run(Command::NewTab),
            (ID_BACK, BN_CLICKED) => app.run(Command::Back),
            (ID_FORWARD, BN_CLICKED) => app.run(Command::Forward),
            (ID_RELOAD, BN_CLICKED) => app.run(Command::Reload),
            (ID_DOWNLOADS, BN_CLICKED) => app.run(Command::Downloads),
            (ID_REC, BN_CLICKED) => app.run(Command::Record),
            (ID_MENU, BN_CLICKED) => app.run(Command::Menu),
            (id, BN_CLICKED) if id >= panel::TITLE => app.panel_command(id),
            _ => {}
        },
        WM_TIMER => match w.0 {
            TIMER_PLAY => app.play_tick(),
            TIMER_CSS => app.run_code(false),
            TIMER_JS => app.run_code(true),
            TIMER_TRAIL => app.trail_tick(),
            TIMER_AI => app.ai_tick(),
            TIMER_THEME => {
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_THEME) };
                app.apply_theme();
            }
            TIMER_NOTICE => { let _ = unsafe { DestroyWindow(hwnd) }; }
            _ => app.tick(),
        },
        MSG_KEY => if let Some(c) = command(w.0, l.0) { app.run(c) },
        MSG_CLOSE_TAB => if l.0 != 2 || app.tabs.borrow().len() > 1 || app.may_discard() { app.close_now(w.0) },
        MSG_HOME => app.open_home_row(),
        MSG_CHOOSER => app.choose_files(),
        MSG_AI => app.ai_lines(),
        MSG_NOTICE if app.ai.on => if l.0 as u32 == NIN_BALLOONUSERCLICK {
            let _ = unsafe { SetForegroundWindow(hwnd) };
        },
        MSG_NO_RECORDING => {
            app.show_panel(View::List);
            app.ask("Recording could not start in this tab.", MB_OK | MB_ICONERROR);
        }
        MSG_INSECURE => app.warn_insecure(w.0),
        MSG_BROWSER_DIED => app.browser_died(),
        // A run waits for a person.
        MSG_NOTICE if app.playing().is_some() || !app.unattended => if l.0 as u32 == NIN_BALLOONUSERCLICK && let Some(play) = app.playing() {
            app.activate(&play.tab);
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        },
        MSG_NOTICE => match l.0 as u32 {
            NIN_BALLOONUSERCLICK => {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg("--macros").spawn();
                }
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            NIN_BALLOONTIMEOUT => { let _ = unsafe { DestroyWindow(hwnd) }; }
            _ => {}
        },
        WM_CLOSE if app.unattended => if app.playing().is_some() { app.end_play(STOPPED) } else { let _ = unsafe { DestroyWindow(hwnd) }; },
        WM_CLOSE => app.close_window(),
        WM_ENDSESSION if w.0 != 0 => {
            if app.unattended {
                app.end_play("Windows was shutting down.");
            }
        }
        WM_DESTROY => {
            store::remove_notice(hwnd);
            for tab in app.tabs.take() {
                tab.closed.set(true);
                drop_view(&tab);
            }
            unsafe { PostQuitMessage(app.exit_code.get()) };
        }
        _ => return default(),
    }
    LRESULT(0)
}
