//! The list of visited pages under the address bar.

use crate::history::{self, Visit};
use crate::ui::LINE;
use crate::*;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const ROWS: usize = 6;
const NONE: usize = usize::MAX;

#[derive(Default)]
pub struct Suggest {
    list: Cell<HWND>,
    /// All visited pages, and how long the file was when they were read. Other windows write to it too.
    pages: RefCell<(u64, Vec<Visit>)>,
    rows: RefCell<Vec<Visit>>,
    typed: RefCell<String>,
    /// Row under the mouse.
    hot: Cell<usize>,
}

fn file() -> PathBuf {
    store::data_dir().join("history.jsonl")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl App {
    /// A window of its own, because the page would cover a control of this one.
    pub fn create_suggest(&self) -> Result<()> {
        let list = unsafe {
            CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("LISTBOX"), w!("Suggestions"),
                WS_POPUP | WS_BORDER | WINDOW_STYLE((LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT) as u32),
                0, 0, 0, 0, Some(self.hwnd), None, None, None)?
        };
        self.suggest.list.set(list);
        Ok(())
    }

    /// Notes that a page was visited. Private windows, AI apps and running macros leave no trace here.
    pub fn remember(&self, tab: &Tab) {
        let url = tab.url.borrow().clone();
        if self.private || self.ai.on || self.playing().is_some_and(|p| p.tab.id == tab.id) || !history::may_keep(&url) || *tab.remembered.borrow() == url {
            return;
        }
        // Not worth a message: only the suggestion is missing then.
        let _ = history::add(&file(), &Visit { url: url.clone(), title: tab.title.borrow().clone(), count: 1, at: now() });
        *tab.remembered.borrow_mut() = url;
    }

    pub fn forget_all(&self) -> std::io::Result<()> {
        self.suggest.pages.take();
        match std::fs::remove_file(file()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn is_suggest(&self, window: HWND) -> bool {
        window == self.suggest.list.get()
    }

    pub fn suggesting(&self) -> bool {
        unsafe { IsWindowVisible(self.suggest.list.get()) }.as_bool()
    }

    pub fn hide_suggest(&self) {
        if self.suggesting() {
            let _ = unsafe { ShowWindow(self.suggest.list.get(), SW_HIDE) };
        }
    }

    /// The text of the address bar changed.
    pub fn address_changed(&self) {
        // Only typing marks the text as modified.
        if self.send(self.address, EM_GETMODIFY, 0, 0) == 0 {
            return;
        }
        let typed = self.label_of(ID_ADDRESS);
        let size = std::fs::metadata(file()).map_or(0, |m| m.len());
        if self.suggest.pages.borrow().0 != size {
            let all = history::load(&file());
            let size = std::fs::metadata(file()).map_or(0, |m| m.len());
            *self.suggest.pages.borrow_mut() = (size, all);
        }
        let rows = history::suggest(&self.suggest.pages.borrow().1, &typed, now(), ROWS);
        *self.suggest.typed.borrow_mut() = typed;
        let (count, list) = (rows.len() as i32, self.suggest.list.get());
        self.send(list, LB_RESETCONTENT, 0, 0);
        for v in &rows {
            let text = HSTRING::from(format!("{} {}", v.title, history::readable(&v.url)));
            self.send(list, LB_ADDSTRING, 0, text.as_ptr() as isize);
        }
        *self.suggest.rows.borrow_mut() = rows;
        self.suggest.hot.set(NONE);
        if count == 0 {
            return self.hide_suggest();
        }
        let theme = self.theme.get();
        theme.apply_control(list, false);
        let round = DWMWCP_ROUNDSMALL;
        let _ = unsafe { DwmSetWindowAttribute(list, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4) };
        let row = self.px(46);
        self.send(list, LB_SETITEMHEIGHT, 0, row as isize);
        let mut area = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut area) };
        let pill = self.pill(area);
        let mut at = POINT { x: pill.left, y: pill.bottom + self.px(4) };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut at);
            let _ = SetWindowPos(list, Some(HWND_TOP), at.x, at.y, pill.right - pill.left, row * count + 2, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(list), None, true);
        }
    }

    /// Keys in the address bar and the mouse in the list. True if that was all there is to do.
    pub fn suggest_input(&'static self, msg: &MSG) -> bool {
        if !self.suggesting() {
            return false;
        }
        let list = self.suggest.list.get();
        if msg.hwnd == list {
            let hit = self.send(list, LB_ITEMFROMPOINT, 0, msg.lParam.0);
            let row = if hit >> 16 == 0 { hit as usize } else { NONE };
            match msg.message {
                WM_MOUSEMOVE => if self.suggest.hot.replace(row) != row {
                    let _ = unsafe { InvalidateRect(Some(list), None, false) };
                },
                WM_LBUTTONUP => {
                    let url = self.suggest.rows.borrow().get(row).map(|v| v.url.clone());
                    if let Some(url) = url {
                        self.set_label(ID_ADDRESS, &url);
                        self.open_address();
                    }
                }
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {}
                _ => return false,
            }
            // The list would take the keyboard away from the address bar.
            return true;
        }
        if msg.hwnd != self.address || msg.message != WM_KEYDOWN {
            return false;
        }
        let key = VIRTUAL_KEY(msg.wParam.0 as u16);
        if key == VK_ESCAPE {
            self.put_address(&self.suggest.typed.borrow().clone());
            self.hide_suggest();
            return true;
        }
        if key != VK_DOWN && key != VK_UP {
            return false;
        }
        // Past the ends comes what was typed.
        let count = self.suggest.rows.borrow().len() as isize;
        let now = self.send(list, LB_GETCURSEL, 0, 0);
        let next = if key == VK_DOWN { if now + 1 < count { now + 1 } else { -1 } } else if now < 0 { count - 1 } else { now - 1 };
        self.send(list, LB_SETCURSEL, next as usize, 0);
        let text = if next < 0 { self.suggest.typed.borrow().clone() } else { self.suggest.rows.borrow()[next as usize].url.clone() };
        self.put_address(&text);
        true
    }

    fn put_address(&self, text: &str) {
        self.set_label(ID_ADDRESS, text);
        self.send(self.address, EM_SETMODIFY, 1, 0); // so that a page that is loading does not replace it
        self.send(self.address, EM_SETSEL, text.encode_utf16().count(), -1);
    }

    pub fn draw_suggest(&self, item: &DRAWITEMSTRUCT) {
        let (t, f, r, i) = (self.theme.get(), self.fonts.get(), item.rcItem, item.itemID as usize);
        ui::fill(item.hDC, &r, t.field);
        let rows = self.suggest.rows.borrow();
        let Some(v) = rows.get(i) else { return };
        let chosen = item.itemState.0 & ODS_SELECTED.0 != 0;
        if chosen || self.suggest.hot.get() == i {
            let inner = RECT { left: r.left + self.px(3), top: r.top + self.px(2), right: r.right - self.px(3), bottom: r.bottom - self.px(2) };
            ui::rounded(item.hDC, &inner, self.px(6), t.hover, (chosen || t.contrast).then_some((t.accent, self.px(2))));
        }
        let line = |top: i32| RECT { left: r.left + self.px(12), top: r.top + self.px(top), right: r.right - self.px(12), bottom: r.top + self.px(top + 20) };
        let address = history::readable(&v.url);
        // An address without encryption must look like one.
        let address = if v.url.starts_with("http://") { format!("http://{address}") } else { address };
        if v.title.is_empty() {
            return ui::label(item.hDC, f.text, &address, line(13), t.text, LINE);
        }
        ui::label(item.hDC, f.text, &v.title, line(3), t.text, LINE);
        ui::label(item.hDC, f.text, &address, line(23), t.dim, LINE);
    }
}
