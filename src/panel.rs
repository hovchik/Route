//! The Macros side panel and the new-tab page. Both are native controls, so keyboard and screen readers work.

use crate::automation::Auto;
use crate::macros::*;
use crate::tools::*;
use crate::ui::LINE;
use crate::*;

#[derive(Clone, Copy, PartialEq)]
pub enum View {
    Hidden,
    List,
    /// Recording or running.
    Live,
    Edit,
    /// The developer tools in tools.rs.
    Lab,
    /// What an AI app does in this window.
    Ai,
}

pub struct Panel {
    pub view: Cell<View>,
    macros: RefCell<Vec<(Macro, Option<LastRun>)>>,
    draft: RefCell<Option<(Macro, bool)>>,
    /// Set while the program fills a control, so that it is not taken for typing.
    filling: Cell<bool>,
    dates: RefCell<Vec<Time>>,
    home: RefCell<Vec<Home>>,
}

impl Default for Panel {
    fn default() -> Panel {
        Panel { view: Cell::new(View::Hidden), macros: RefCell::default(), draft: RefCell::default(),
            filling: Cell::default(), dates: RefCell::default(), home: RefCell::default() }
    }
}

/// A row of the new-tab page.
enum Home {
    Run(Macro),
    Reopen(String),
}

pub const TITLE: usize = 200;
pub const CLOSE: usize = 201;
pub const LIST: usize = 202;
pub const PRIMARY: usize = 203;
pub const RUN: usize = 204;
pub const EDIT: usize = 205;
pub const DELETE: usize = 206;
pub const NAME: usize = 208;
pub const STEPS: usize = 210;
pub const STEP: usize = 211;
pub const REMOVE: usize = 212;
pub const REPEAT: usize = 214;
pub const DATE: usize = 215;
pub const CLOCK: usize = 216;
pub const DAY: usize = 217; // to 223
pub const CANCEL: usize = 224;
pub const STATUS: usize = 225;
const NAME_LABEL: usize = 207;
const STEPS_LABEL: usize = 209;
const WHEN_LABEL: usize = 213;
const STEP_LABEL: usize = 226;
pub const HOME: usize = 110;
pub const HOME_TITLE: usize = 111;
pub const HOME_TEXT: usize = 112;

pub const WIDTH: i32 = 340;
/// Code needs longer lines.
pub const LAB_WIDTH: i32 = 440;
/// Lists whose rows are drawn here.
pub const LISTS: [usize; 4] = [LIST, STEPS, HOME, RESULTS];
/// Text fields inside a frame that the window draws.
pub const FIELDS: [usize; 5] = [NAME, STEP, VALUE, CSS, JS];
pub const COMBOS: [usize; 5] = [REPEAT, DATE, CLOCK, TOOL, FROM];
const REPEATS: [(&str, Option<Repeat>); 5] = [("Only when I run it", None), ("Once", Some(Repeat::Once)), ("Every hour", Some(Repeat::Hourly)),
    ("Every day", Some(Repeat::Daily)), ("On chosen days", Some(Repeat::Weekly))];

impl App {
    /// Creation order is the Tab key order, and puts each label before its field.
    pub fn create_panel(&self) -> Result<()> {
        let list = WS_TABSTOP.0 | WS_VSCROLL.0 | (LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32;
        let (stop, edit) = (WS_TABSTOP.0, WS_TABSTOP.0 | ES_AUTOHSCROLL as u32);
        let combo = WS_TABSTOP.0 | WS_VSCROLL.0;
        let day = stop | (BS_AUTOCHECKBOX | BS_PUSHLIKE) as u32;
        let (button, label) = (w!("BUTTON"), w!("STATIC"));
        for (class, text, id, style) in [
            (label, "", HOME_TITLE, 0), (label, "", HOME_TEXT, 0), (w!("LISTBOX"), "", HOME, list),
            (label, "Macros", TITLE, 0x200 /* SS_CENTERIMAGE */), (button, "Close panel", CLOSE, stop), (label, "", STATUS, 0),
            (w!("LISTBOX"), "", LIST, list),
            (label, "Name", NAME_LABEL, 0), (w!("EDIT"), "", NAME, edit),
            (label, "Steps", STEPS_LABEL, 0), (w!("LISTBOX"), "", STEPS, list),
            (label, "Name of the selected step", STEP_LABEL, 0), (w!("EDIT"), "", STEP, edit), (button, "Remove step", REMOVE, stop),
            (label, "When to run", WHEN_LABEL, 0), (w!("COMBOBOX"), "", REPEAT, combo | CBS_DROPDOWNLIST as u32),
            (w!("COMBOBOX"), "", DATE, combo | CBS_DROPDOWNLIST as u32), (w!("COMBOBOX"), "", CLOCK, combo | (CBS_DROPDOWN | CBS_AUTOHSCROLL) as u32),
        ] {
            self.create_child(class, text, id, style)?;
        }
        let code = WS_TABSTOP.0 | WS_VSCROLL.0 | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
        for (class, text, id, style) in [
            (w!("COMBOBOX"), "", TOOL, combo | CBS_DROPDOWNLIST as u32),
            (label, "Macro", FROM_LABEL, 0), (w!("COMBOBOX"), "", FROM, combo | CBS_DROPDOWNLIST as u32),
            (label, "Value", VALUE_LABEL, 0), (w!("EDIT"), "", VALUE, edit),
            (label, "CSS", CSS_LABEL, 0), (w!("EDIT"), "", CSS, code), (label, "JavaScript", JS_LABEL, 0), (w!("EDIT"), "", JS, code),
            (w!("LISTBOX"), "", RESULTS, list),
        ] {
            self.create_child(class, text, id, style)?;
        }
        for (i, name) in DAYS.iter().enumerate() {
            self.create_child(button, name, DAY + i, day)?;
        }
        for (text, id) in [("Record new macro", PRIMARY), ("Run", RUN), ("Edit", EDIT), ("Delete", DELETE), ("Cancel", CANCEL)] {
            self.create_child(button, text, id, stop)?;
        }
        for text in TOOLS {
            self.add_text(TOOL, CB_ADDSTRING, text);
        }
        self.send(self.ctl(TOOL), CB_SETCURSEL, 0, 0);
        for id in [CSS, JS] {
            self.send(self.ctl(id), EM_SETLIMITTEXT, 1_000_000, 0);
        }
        self.send(self.ctl(VALUE), EM_SETLIMITTEXT, 300, 0);
        for (text, _) in REPEATS {
            self.add_text(REPEAT, CB_ADDSTRING, text);
        }
        for i in 0..48 {
            self.add_text(CLOCK, CB_ADDSTRING, &format!("{:02}:{:02}", i / 2, i % 2 * 30));
        }
        self.send(self.ctl(CLOCK), CB_LIMITTEXT, 8, 0);
        for id in [NAME, STEP] {
            self.send(self.ctl(id), EM_SETLIMITTEXT, 100, 0);
        }
        Ok(())
    }

    pub fn add_text(&self, id: usize, msg: u32, text: &str) {
        let text = HSTRING::from(text);
        self.send(self.ctl(id), msg, 0, text.as_ptr() as isize);
    }

    pub fn selected(&self, id: usize) -> Option<usize> {
        usize::try_from(self.send(self.ctl(id), LB_GETCURSEL, 0, 0)).ok()
    }

    /// Fills a list, keeping the selection unless `select` says otherwise.
    pub fn fill_list(&self, id: usize, rows: &[String], select: Option<usize>) {
        let list = self.ctl(id);
        let keep = select.or(self.selected(id));
        self.send(list, WM_SETREDRAW, 0, 0);
        self.send(list, LB_RESETCONTENT, 0, 0);
        for row in rows {
            self.add_text(id, LB_ADDSTRING, row);
        }
        if let Some(i) = keep.filter(|_| !rows.is_empty()) {
            self.send(list, LB_SETCURSEL, i.min(rows.len() - 1), 0);
        }
        self.send(list, WM_SETREDRAW, 1, 0);
        let _ = unsafe { InvalidateRect(Some(list), None, true) };
    }

    pub fn set_view(&'static self, view: View) {
        self.panel.view.set(view);
        if view != View::Lab {
            self.unhook();
        }
        if view == View::List {
            self.panel.draft.take();
        }
        self.refresh_panel();
        self.layout();
    }

    pub fn show_panel(&'static self, view: View) {
        self.set_view(view);
        match view {
            View::Hidden => self.focus_content(),
            View::List => self.focus(if self.panel.macros.borrow().is_empty() { PRIMARY } else { LIST }),
            View::Edit => self.focus(NAME),
            View::Lab => self.focus(TOOL),
            View::Live | View::Ai => {}
        }
    }

    fn focus(&self, id: usize) {
        if !self.unattended {
            let _ = unsafe { SetFocus(Some(self.ctl(id))) };
        }
    }

    pub fn toggle_panel(&'static self) {
        match self.panel.view.get() {
            View::Hidden if self.ai.on => self.show_panel(View::Ai),
            View::Ai => self.show_panel(View::Hidden),
            View::Hidden => self.show_panel(View::List),
            View::Lab if self.playing().is_none() => self.show_panel(View::List),
            View::List => self.show_panel(View::Hidden),
            _ => {}
        }
    }

    /// Brings the panel up to date with the files, the recording or the run.
    pub fn refresh_panel(&'static self) {
        let auto = self.auto.borrow().clone();
        let _ = unsafe { InvalidateRect(Some(self.ctl(ID_REC)), None, false) };
        self.set_label(ID_REC, if matches!(auto, Some(Auto::Rec(_))) { "Stop recording" } else { "Record a macro" });
        match (self.panel.view.get(), auto) {
            (View::Hidden, _) => {}
            (View::Lab, _) => self.refresh_lab(),
            (View::Ai, _) => self.refresh_ai(),
            (View::List, _) => {
                *self.panel.macros.borrow_mut() = store::load_all();
                let rows: Vec<_> = self.panel.macros.borrow().iter().map(|(m, last)| [m.name.clone(), when(m), result(last)].join(". ")).collect();
                self.set_label(TITLE, "Macros");
                self.set_label(STATUS, if self.private { "Macros recorded here are saved on this PC, but always run in a private window." }
                    else if rows.is_empty() { "A macro repeats what you do on a website. Record one, then run it yourself or on a schedule." }
                    else { "" });
                self.set_label(PRIMARY, "Record new macro");
                self.fill_list(LIST, &rows, if self.selected(LIST).is_none() { Some(0) } else { None });
                for id in [RUN, EDIT, DELETE] {
                    let _ = unsafe { EnableWindow(self.ctl(id), !rows.is_empty()) };
                }
            }
            (View::Live, Some(Auto::Rec(rec))) => {
                self.set_label(TITLE, "Recording");
                self.set_label(STATUS, "Use this tab as usual. Passwords and card details are not recorded.");
                self.set_label(PRIMARY, "Stop recording");
                let rows = step_rows(&rec.steps.borrow());
                self.fill_list(STEPS, &rows, rows.len().checked_sub(1));
            }
            (View::Live, Some(Auto::Play(play))) => {
                self.set_label(TITLE, &format!("Running {}", play.mac.name));
                let person = play.person.get().is_some();
                self.set_label(STATUS, if person { "Solve the CAPTCHA in the page. The macro then goes on by itself. If it does not, press Continue." } else { "" });
                self.set_label(PRIMARY, if person { "Continue" } else { "Stop" });
                self.set_label(CANCEL, "Stop");
                self.fill_list(STEPS, &step_rows(&play.mac.steps), Some(play.at.get()));
            }
            _ => {}
        }
        self.refresh_home();
    }

    // ---- edit ----

    pub fn edit_macro(&'static self, mac: Macro, new: bool) {
        self.panel.filling.set(true);
        self.set_label(TITLE, if new { "Save macro" } else { "Edit macro" });
        self.set_label(PRIMARY, "Save");
        self.set_label(CANCEL, "Cancel");
        self.set_label(NAME, &mac.name);
        let first_bad = mac.steps.iter().position(Step::unsupported).unwrap_or(0);
        self.fill_list(STEPS, &step_rows(&mac.steps), Some(first_bad));

        let today = store::now();
        let day = std::iter::successors(Some(today), |d| Some(d.next_day()));
        let dates: Vec<Time> = day.take(60).collect();
        self.send(self.ctl(DATE), CB_RESETCONTENT, 0, 0);
        for (i, d) in dates.iter().enumerate() {
            let name = match i { 0 => "Today", 1 => "Tomorrow", _ => &DAYS[(store::weekday() + i) % 7][..3] };
            self.add_text(DATE, CB_ADDSTRING, &format!("{name}, {}", &d.to_string()[..10]));
        }
        // One that has passed must not quietly become tomorrow.
        let s = mac.schedule.clone().filter(|s| s.first(today).is_some());
        let repeat = REPEATS.iter().position(|(_, r)| *r == s.as_ref().map(|s| s.repeat)).unwrap_or(0);
        self.send(self.ctl(REPEAT), CB_SETCURSEL, repeat, 0);
        let at = s.as_ref().map_or(Time { hour: 9, minute: 0, ..today }, |s| s.at);
        let date = dates.iter().position(|d| (d.year, d.month, d.day) == (at.year, at.month, at.day)).unwrap_or(1);
        self.send(self.ctl(DATE), CB_SETCURSEL, date, 0);
        self.set_label(CLOCK, &format!("{:02}:{:02}", at.hour, at.minute));
        let days = s.map_or(0b1_1111, |s| s.days);
        for i in 0..7 {
            self.send(self.ctl(DAY + i), BM_SETCHECK, (days >> i & 1) as usize, 0);
        }
        *self.panel.dates.borrow_mut() = dates;
        *self.panel.draft.borrow_mut() = Some((mac, new));
        self.panel.filling.set(false);
        self.step_selected();
        self.show_panel(View::Edit);
    }

    pub fn repeat(&self) -> Option<Repeat> {
        REPEATS.get(self.send(self.ctl(REPEAT), CB_GETCURSEL, 0, 0) as usize).and_then(|r| r.1)
    }

    pub fn step_selected(&self) {
        let name = self.selected(STEPS).and_then(|i| Some(self.panel.draft.borrow().as_ref()?.0.steps.get(i)?.name.clone()));
        if let Some(name) = name {
            self.panel.filling.set(true);
            self.set_label(STEP, &name);
            self.panel.filling.set(false);
        }
    }

    pub fn step_renamed(&self) {
        if self.panel.filling.get() || self.panel.view.get() != View::Edit {
            return;
        }
        let name = self.label_of(STEP);
        let Some(i) = self.selected(STEPS) else { return };
        let rows = {
            let mut draft = self.panel.draft.borrow_mut();
            let Some(step) = draft.as_mut().and_then(|d| d.0.steps.get_mut(i)) else { return };
            step.name = if name.trim().is_empty() { step.describe() } else { name };
            step_rows(&draft.as_ref().unwrap().0.steps)
        };
        self.fill_list(STEPS, &rows, Some(i));
    }

    pub fn remove_step(&'static self) {
        let Some(i) = self.selected(STEPS) else { return };
        let rows = {
            let mut draft = self.panel.draft.borrow_mut();
            let Some(steps) = draft.as_mut().map(|d| &mut d.0.steps).filter(|s| i < s.len()) else { return };
            steps.remove(i);
            step_rows(steps)
        };
        self.fill_list(STEPS, &rows, Some(i));
        self.step_selected();
        self.focus(STEPS);
    }

    fn save_macro(&'static self) {
        let Some((mut mac, _)) = self.panel.draft.borrow().clone() else { return };
        let stop = |message: &str, id| {
            self.ask(message, MB_OK | MB_ICONINFORMATION);
            self.focus(id);
        };
        mac.name = self.label_of(NAME).trim().to_string();
        if mac.name.is_empty() {
            return stop("Give the macro a name.", NAME);
        }
        if mac.steps.is_empty() {
            return stop("The macro has no steps left. Cancel, then record it again.", STEPS);
        }
        if let Some(i) = mac.steps.iter().position(Step::unsupported) {
            self.send(self.ctl(STEPS), LB_SETCURSEL, i, 0);
            self.step_selected();
            return stop("Macros cannot enter passwords, card details or codes, or repeat some other things. \
                Remove the steps marked \"Cannot be replayed\".\n\nIf the site needs a sign-in, stay signed in to it in Skiff.", STEPS);
        }
        mac.schedule = match self.repeat() {
            None => None,
            Some(repeat) => {
                let clock = if repeat == Repeat::Hourly { Some((0, 0)) } else { parse_clock(&self.label_of(CLOCK)) };
                let Some((hour, minute)) = clock else {
                    return stop("Enter a time such as 09:00 or 5:30 pm.", CLOCK);
                };
                let date = self.send(self.ctl(DATE), CB_GETCURSEL, 0, 0) as usize;
                let date = self.panel.dates.borrow().get(date).copied().unwrap_or(store::now());
                let days = (0..7).filter(|i| self.send(self.ctl(DAY + i), BM_GETCHECK, 0, 0) == 1).fold(0, |all, i| all | 1 << i);
                if repeat == Repeat::Weekly && days == 0 {
                    return stop("Choose at least one day.", DAY);
                }
                Some(Schedule { repeat, at: Time { hour, minute, ..date }, days })
            }
        };
        let risky: Vec<_> = mac.steps.iter().filter(|s| s.risky).map(|s| s.name.as_str()).collect();
        if mac.schedule.is_some() && !risky.is_empty() {
            let more = if risky.len() > 8 { format!("\n…and {} more", risky.len() - 8) } else { String::new() };
            let question = format!("These steps may buy, send or delete something, and will repeat without asking you:\n\n{}{more}\n\n\
                Schedule this macro?", risky[..risky.len().min(8)].join("\n"));
            if self.ask(&question, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
                return;
            }
        }
        match store::save(mac) {
            Ok(()) => self.show_panel(View::List),
            Err(e) => { self.ask(&e, MB_OK | MB_ICONWARNING); }
        }
    }

    /// Asks before a recording that was not saved is lost. True if it may go.
    pub fn may_discard(&'static self) -> bool {
        let new = self.panel.draft.borrow().as_ref().is_some_and(|d| d.1);
        !(new || self.recording().is_some())
            || self.ask("Discard this recording? It has not been saved.", MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) == IDYES
    }

    pub fn panel_command(&'static self, id: usize) {
        let mac = || self.selected(LIST).and_then(|i| self.panel.macros.borrow().get(i).map(|(m, _)| m.clone()));
        match (id, self.panel.view.get()) {
            (_, View::Lab) => self.lab_command(id),
            (_, View::Ai) => self.ai_command(id),
            (PRIMARY, View::List) => self.start_recording(),
            (PRIMARY, View::Live) if self.playing().is_some_and(|p| p.person.get().is_some()) => self.go_on_after_person(true),
            (PRIMARY | CANCEL, View::Live) => self.stop_automation(),
            (PRIMARY, View::Edit) => self.save_macro(),
            (CLOSE, View::List) => self.show_panel(View::Hidden),
            (CANCEL, _) => if self.may_discard() { self.show_panel(View::List) },
            (RUN, _) => if let Some(m) = mac() { self.play(m) },
            (EDIT, _) => if let Some(m) = mac() { self.edit_macro(m, false) },
            (DELETE, _) => if let Some(m) = mac()
                && self.ask(&format!("Delete the macro \"{}\" and its schedule?", m.name), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) == IDYES
            {
                if let Err(e) = store::delete(&m.id) {
                    self.ask(&e, MB_OK | MB_ICONWARNING);
                }
                self.show_panel(View::List);
            },
            (REMOVE, _) => self.remove_step(),
            _ => {}
        }
    }

    pub fn stop_automation(&'static self) {
        if self.recording().is_some() { self.stop_recording() } else { self.end_play(STOPPED) }
    }

    // ---- new-tab page ----

    pub fn refresh_home(&self) {
        let rows = {
            let mut home = self.panel.home.borrow_mut();
            home.clear();
            home.extend(store::load_all().into_iter().take(6).map(|(m, _)| Home::Run(m)));
            home.extend(self.closed_urls.borrow().iter().rev().take(6).map(|u| Home::Reopen(u.clone())));
            home.iter().map(|h| match h {
                Home::Run(m) => format!("Run {}", m.name),
                Home::Reopen(url) => format!("Reopen {url}"),
            }).collect::<Vec<_>>()
        };
        self.set_label(HOME_TITLE, if self.private { "Private window" } else { "New tab" });
        self.set_label(HOME_TEXT, if self.private { "History, cookies and site data are deleted when you close your private windows. Downloads stay on this PC." }
            else if rows.is_empty() { "Your macros and recently closed tabs will be listed here." }
            else { "Macros and recently closed tabs" });
        self.fill_list(HOME, &rows, Some(0));
    }

    pub fn open_home_row(&'static self) {
        let Some(i) = self.selected(HOME) else { return };
        let action = {
            let mut home = self.panel.home.borrow_mut();
            if i >= home.len() { return }
            home.remove(i)
        };
        match action {
            Home::Run(m) => self.play(m),
            Home::Reopen(url) => {
                let mut closed = self.closed_urls.borrow_mut();
                if let Some(at) = closed.iter().rposition(|u| *u == url) {
                    closed.remove(at);
                }
                drop(closed);
                if let Some(tab) = self.active_tab() {
                    self.navigate(&tab, &url);
                    self.record_command(&tab, Action::Go(url));
                    self.focus_page();
                }
            }
        }
        self.refresh_home();
    }

    // ---- layout and drawing ----

    /// Controls the panel shows now, with their places.
    pub fn panel_layout(&self, area: RECT) -> Vec<(usize, RECT)> {
        let px = |v| self.px(v);
        let (l, r) = (area.left + px(16), area.right - px(16));
        let mut out = vec![];
        let mut y = area.top + px(8);
        let mut row = |id, h: i32, gap: i32| { out.push((id, RECT { left: l, top: y, right: r, bottom: y + px(h) })); y += px(h + gap) };
        row(TITLE, 32, 4);
        let button = 34;
        let foot = area.bottom - px(button + 16);
        let foot_row = |ids: &[usize], y: i32| -> Vec<(usize, RECT)> {
            let w = (r - l - px(8) * (ids.len() as i32 - 1)) / ids.len() as i32;
            ids.iter().enumerate().map(|(i, id)| {
                let x = l + (w + px(8)) * i as i32;
                (*id, RECT { left: x, top: y, right: x + w, bottom: y + px(button) })
            }).collect()
        };
        match self.panel.view.get() {
            View::Hidden => return vec![],
            View::List => {
                out[0].1.right -= px(40);
                out.push((CLOSE, RECT { left: r - px(32), top: area.top + px(8), right: r, bottom: area.top + px(40) }));
                if self.panel.macros.borrow().is_empty() {
                    out.push((STATUS, RECT { left: l, top: y, right: r, bottom: y + px(64) }));
                    out.extend(foot_row(&[PRIMARY], y + px(72)));
                } else {
                    let actions = foot - px(button + 8);
                    out.push((LIST, RECT { left: area.left + px(8), top: y, right: area.right - px(8), bottom: (actions - px(12)).max(y) }));
                    out.extend(foot_row(&[RUN, EDIT, DELETE], actions));
                    out.extend(foot_row(&[PRIMARY], foot));
                }
            }
            View::Live => {
                let person = self.playing().is_some_and(|p| p.person.get().is_some());
                if person || self.recording().is_some() {
                    row(STATUS, if person { 60 } else { 40 }, 4);
                }
                out.push((STEPS, RECT { left: area.left + px(8), top: y, right: area.right - px(8), bottom: (foot - px(12)).max(y) }));
                out.extend(foot_row(if person { &[PRIMARY, CANCEL] } else { &[PRIMARY] }, foot));
            }
            View::Lab => self.lab_layout(area, y, &mut out),
            View::Ai => self.ai_layout(area, y, &mut out),
            View::Edit => {
                row(NAME_LABEL, 18, 2);
                row(NAME, 30, 10);
                row(STEPS_LABEL, 18, 2);
                let repeat = self.repeat();
                let extra = match repeat { None | Some(Repeat::Hourly) => 0, Some(Repeat::Weekly) => 80, _ => 40 };
                let mut y2 = foot - px(12 + 62 + extra);
                let step = y2 - px(62);
                let list = RECT { left: area.left + px(8), top: y, right: area.right - px(8), bottom: (step - px(8)).max(y + px(44)) };
                out.push((STEPS, list));
                out.push((STEP_LABEL, RECT { left: l, top: step, right: r, bottom: step + px(18) }));
                out.push((STEP, RECT { left: l, top: step + px(20), right: r - px(108), bottom: step + px(50) }));
                out.push((REMOVE, RECT { left: r - px(100), top: step + px(20), right: r, bottom: step + px(50) }));
                out.push((WHEN_LABEL, RECT { left: l, top: y2, right: r, bottom: y2 + px(18) }));
                y2 += px(20);
                // The height of a drop-down includes its open list.
                let drop = |x, y, right| RECT { left: x, top: y, right, bottom: y + px(280) };
                out.push((REPEAT, drop(l, y2, r)));
                y2 += px(38);
                match repeat {
                    Some(Repeat::Once) => {
                        out.push((DATE, drop(l, y2, r - px(108))));
                        out.push((CLOCK, drop(r - px(100), y2, r)));
                    }
                    Some(Repeat::Daily) => out.push((CLOCK, drop(l, y2, l + px(100)))),
                    Some(Repeat::Weekly) => {
                        let ids: Vec<_> = (DAY..DAY + 7).collect();
                        let w = (r - l - px(4) * 6) / 7;
                        for (i, id) in ids.iter().enumerate() {
                            let x = l + (w + px(4)) * i as i32;
                            out.push((*id, RECT { left: x, top: y2, right: x + w, bottom: y2 + px(32) }));
                        }
                        out.push((CLOCK, drop(l, y2 + px(40), l + px(100))));
                    }
                    _ => {}
                }
                out.extend(foot_row(&[PRIMARY, CANCEL], foot));
            }
        }
        out
    }

    pub fn home_layout(&self, area: RECT) -> Vec<(usize, RECT)> {
        let px = |v| self.px(v);
        let width = (area.right - area.left - px(48)).clamp(0, px(560));
        let left = (area.left + area.right - width) / 2;
        let top = area.top + ((area.bottom - area.top) / 6).max(px(16));
        let rows = self.panel.home.borrow().len() as i32;
        let line = |y, h| RECT { left, top: top + px(y), right: left + width, bottom: top + px(y + h) };
        let mut out = vec![(HOME_TITLE, line(0, 32)), (HOME_TEXT, line(36, 40))];
        if rows > 0 {
            let mut list = line(68, 0);
            list.bottom = (list.top + rows * px(40) + px(2)).min(area.bottom - px(8)).max(list.top);
            out.push((HOME, list));
        }
        out
    }

    pub fn row_height(&self, id: usize) -> i32 {
        self.px(match id { LIST | RESULTS => 72, STEPS => 44, _ => 40 })
    }

    pub fn draw_row(&self, item: &DRAWITEMSTRUCT) {
        let (t, f, i) = (self.theme.get(), self.fonts.get(), item.itemID as usize);
        let chosen = item.itemState.0 & ODS_SELECTED.0 != 0;
        let focus = item.itemState.0 & ODS_FOCUS.0 != 0;
        let r = item.rcItem;
        ui::fill(item.hDC, &r, t.bar);
        if item.itemID == u32::MAX {
            return;
        }
        if chosen {
            let outline = (focus || t.contrast).then_some((t.accent, self.px(2)));
            let inner = RECT { left: r.left + 1, top: r.top + self.px(1), right: r.right - 1, bottom: r.bottom - self.px(1) };
            ui::rounded(item.hDC, &inner, self.px(6), t.hover, outline);
        }
        let warn = |s: &str, bad: bool| (s.to_string(), if bad { t.warn } else { t.dim });
        if item.CtlID as usize == RESULTS {
            let Some(row) = self.lab_row(i) else { return };
            let at = |top: i32, h: i32| RECT { left: r.left + self.px(8), top: r.top + self.px(top), right: r.right - self.px(8), bottom: r.top + self.px(top + h) };
            ui::label(item.hDC, f.text, &row.text, at(6, 20), t.text, LINE);
            let note = DT_WORDBREAK | DT_END_ELLIPSIS | DT_EDITCONTROL;
            return ui::label(item.hDC, f.text, &row.note, at(27, 40), if row.bad { t.warn } else { t.dim }, note);
        }
        let lines: Vec<(String, COLORREF)> = match item.CtlID as usize {
            LIST => {
                let macros = self.panel.macros.borrow();
                let Some((m, last)) = macros.get(i) else { return };
                vec![(m.name.clone(), t.text), warn(&when(m), false), warn(&result(last), last.as_ref().is_some_and(|l| !l.error.is_empty()))]
            }
            STEPS => {
                let show = |s: &Step| vec![(s.name.clone(), t.text), warn(&note(s), s.unsupported() || s.risky)];
                let draft = self.panel.draft.borrow();
                let lines = match (&*self.auto.borrow(), &*draft) {
                    (Some(Auto::Rec(rec)), _) => rec.steps.borrow().get(i).map(show),
                    (Some(Auto::Play(p)), _) => p.mac.steps.get(i).map(show),
                    (_, Some((m, _))) => m.steps.get(i).map(show),
                    _ => None,
                };
                let Some(mut lines) = lines else { return };
                lines.retain(|l| !l.0.is_empty());
                lines
            }
            _ => {
                let home = self.panel.home.borrow();
                let Some(row) = home.get(i) else { return };
                let (glyph, name) = match row {
                    Home::Run(m) => ("\u{E768}", format!("Run {}", m.name)),
                    Home::Reopen(url) => ("\u{E81C}", url.clone()),
                };
                let mut icon = r;
                icon.right = icon.left + self.px(40);
                ui::label(item.hDC, f.icon, glyph, icon, t.accent, ui::MIDDLE);
                let r = RECT { left: icon.right, right: r.right - self.px(8), ..r };
                ui::label(item.hDC, f.text, &name, r, t.text, LINE);
                return;
            }
        };
        let h = self.px(20);
        let mut top = r.top + (r.bottom - r.top - h * lines.len() as i32) / 2;
        for (s, color) in lines {
            ui::label(item.hDC, f.text, &s, RECT { left: r.left + self.px(8), top, right: r.right - self.px(8), bottom: top + h }, color, LINE);
            top += h;
        }
    }
}

fn when(m: &Macro) -> String {
    let when = m.schedule.as_ref().map_or("Not scheduled".into(), Schedule::describe);
    if m.private { format!("Private. {when}") } else { when }
}

fn result(last: &Option<LastRun>) -> String {
    match last {
        None => "Not run yet".into(),
        Some(l) if l.error.is_empty() => format!("Worked, {}", l.at),
        Some(l) => format!("Failed, {}. {}", l.at, l.error),
    }
}

fn note(s: &Step) -> String {
    if s.unsupported() { "Cannot be replayed. Remove this step.".into() }
    else if s.risky { "May buy, send or delete something".into() }
    else { String::new() }
}

fn step_rows(steps: &[Step]) -> Vec<String> {
    steps.iter().map(|s| [s.name.clone(), note(s)].join(". ")).collect()
}
