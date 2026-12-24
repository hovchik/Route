//! Colours, fonts and drawing. Nothing here knows about tabs or macros.

use std::cell::Cell;
use std::result::Result::Ok; // GDI+ has a constant of the same name
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Controls::SetWindowTheme;
use windows::Win32::UI::HiDpi::SystemParametersInfoForDpi;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub contrast: bool,
    pub strip: COLORREF,
    pub bar: COLORREF,
    pub field: COLORREF,
    pub text: COLORREF,
    pub dim: COLORREF,
    pub hover: COLORREF,
    pub line: COLORREF,
    pub accent: COLORREF,
    pub on_accent: COLORREF,
    pub warn: COLORREF,
    pub bar_brush: HBRUSH,
    pub field_brush: HBRUSH,
}

const fn rgb(v: u32) -> COLORREF {
    COLORREF((v & 0xFF) << 16 | (v & 0xFF00) | v >> 16)
}

impl Theme {
    pub fn load(private: bool) -> Theme {
        let mut hc = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
        let _ = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, Some(&mut hc as *mut _ as _), Default::default()) };
        let contrast = hc.dwFlags.0 & HCF_HIGHCONTRASTON.0 != 0;
        let (mut light, mut size) = (1u32, 4u32);
        let _ = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut light as *mut _ as _), Some(&mut size))
        };
        let dark = !contrast && (private || light == 0);
        let sys = |i| COLORREF(unsafe { GetSysColor(i) });
        // strip, bar, field, text, dim, hover, line, accent, on_accent, warn
        let c = if contrast {
            [sys(COLOR_WINDOW), sys(COLOR_WINDOW), sys(COLOR_WINDOW), sys(COLOR_WINDOWTEXT), sys(COLOR_WINDOWTEXT),
             sys(COLOR_WINDOW), sys(COLOR_WINDOWTEXT), sys(COLOR_HIGHLIGHT), sys(COLOR_HIGHLIGHTTEXT), sys(COLOR_WINDOWTEXT)]
        } else if dark {
            [if private { 0x2B2140 } else { 0x14191C }, 0x20272B, 0x151A1D, 0xE6EBEE, 0x9BA7AE, 0x323C42, 0x3D484F, 0x5CC4C9, 0x06282A, 0xFF9A8B].map(rgb)
        } else {
            [0xDCE3E7, 0xF7F9FA, 0xFFFFFF, 0x1B2226, 0x56616A, 0xE6EBEE, 0xC6CFD5, 0x0B6E75, 0xFFFFFF, 0xB3261E].map(rgb)
        };
        Theme {
            dark, contrast, strip: c[0], bar: c[1], field: c[2], text: c[3], dim: c[4], hover: c[5], line: c[6],
            accent: c[7], on_accent: c[8], warn: c[9],
            bar_brush: unsafe { CreateSolidBrush(c[1]) },
            field_brush: unsafe { CreateSolidBrush(c[2]) },
        }
    }

    pub fn free(&self) {
        unsafe {
            let _ = DeleteObject(self.bar_brush.into());
            let _ = DeleteObject(self.field_brush.into());
        }
    }

    /// Dark frame, menus, scroll bars and drop-downs.
    pub fn apply(&self, window: HWND) {
        let on = BOOL::from(self.dark);
        unsafe {
            let _ = DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
            // Windows has no documented way to ask for dark menus. If these exports go away, menus are light.
            if let Ok(lib) = LoadLibraryW(w!("uxtheme.dll")) {
                if let Some(f) = GetProcAddress(lib, PCSTR(135 as _)) {
                    let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                    set_mode(if self.dark { 2 } else { 3 }); // force dark, force light
                }
                if let Some(f) = GetProcAddress(lib, PCSTR(136 as _)) {
                    let flush: extern "system" fn() = std::mem::transmute(f);
                    flush();
                }
            }
        }
    }

    pub fn apply_control(&self, control: HWND, combo: bool) {
        let name = match (self.dark, combo) { (true, true) => w!("DarkMode_CFD"), (true, false) => w!("DarkMode_Explorer"), _ => w!("Explorer") };
        let _ = unsafe { SetWindowTheme(control, name, PCWSTR::null()) };
    }
}

#[derive(Clone, Copy, Default)]
pub struct Fonts {
    pub text: HFONT,
    pub title: HFONT,
    pub icon: HFONT,
    pub small_icon: HFONT,
    pub code: HFONT,
}

impl Fonts {
    pub fn load(dpi: u32) -> Fonts {
        unsafe {
            let mut m = NONCLIENTMETRICSW { cbSize: size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
            let _ = SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, m.cbSize, Some(&mut m as *mut _ as _), 0, dpi);
            let base = m.lfMessageFont;
            let title = LOGFONTW { lfHeight: base.lfHeight * 4 / 3, lfWeight: 600, ..base };
            let mut icon = LOGFONTW { lfHeight: -(16 * dpi as i32 / 96), lfCharSet: DEFAULT_CHARSET, lfQuality: ANTIALIASED_QUALITY, ..Default::default() };
            // The first name is Windows 11, the second Windows 10. The code points are the same.
            let root = std::env::var("SystemRoot").unwrap_or_default();
            let new = std::path::Path::new(&root).join("Fonts\\SegoeIcons.ttf").exists();
            for (to, from) in icon.lfFaceName.iter_mut().zip(if new { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" }.encode_utf16()) {
                *to = from;
            }
            let small = LOGFONTW { lfHeight: icon.lfHeight * 10 / 16, ..icon };
            let mut code = LOGFONTW { lfFaceName: [0; 32], ..base };
            for (to, from) in code.lfFaceName.iter_mut().zip("Consolas".encode_utf16()) {
                *to = from;
            }
            Fonts { code: CreateFontIndirectW(&code), text: CreateFontIndirectW(&base), title: CreateFontIndirectW(&title), icon: CreateFontIndirectW(&icon), small_icon: CreateFontIndirectW(&small) }
        }
    }

    pub fn free(&self) {
        for f in [self.text, self.title, self.icon, self.small_icon, self.code] {
            let _ = unsafe { DeleteObject(f.into()) };
        }
    }
}

pub fn fill(dc: HDC, r: &RECT, color: COLORREF) {
    unsafe {
        let b = CreateSolidBrush(color);
        FillRect(dc, r, b);
        let _ = DeleteObject(b.into());
    }
}

/// Rounded box with smooth corners, with an outline if `line` is given.
pub fn rounded(dc: HDC, r: &RECT, radius: i32, color: COLORREF, line: Option<(COLORREF, i32)>) {
    thread_local!(static STARTED: Cell<usize> = const { Cell::new(0) });
    let argb = |c: COLORREF| 0xFF00_0000 | (c.0 & 0xFF) << 16 | (c.0 & 0xFF00) | (c.0 >> 16 & 0xFF);
    unsafe {
        if STARTED.get() == 0 {
            let mut token = 0;
            GdiplusStartup(&mut token, &GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() }, std::ptr::null_mut());
            STARTED.set(token);
        }
        let (mut g, mut path, mut brush) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        GdipCreateFromHDC(dc, &mut g);
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipCreatePath(FillModeAlternate, &mut path);
        let (w, h) = (r.right - r.left - 1, r.bottom - r.top - 1);
        let d = (radius * 2).min(w).min(h).max(1);
        GdipAddPathArcI(path, r.left, r.top, d, d, 180.0, 90.0);
        GdipAddPathArcI(path, r.left + w - d, r.top, d, d, 270.0, 90.0);
        GdipAddPathArcI(path, r.left + w - d, r.top + h - d, d, d, 0.0, 90.0);
        GdipAddPathArcI(path, r.left, r.top + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        GdipCreateSolidFill(argb(color), &mut brush);
        GdipFillPath(g, brush as _, path);
        if let Some((c, width)) = line {
            let mut pen = std::ptr::null_mut();
            GdipCreatePen1(argb(c), width as f32, UnitPixel, &mut pen);
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeleteBrush(brush as _);
        GdipDeletePath(path);
        GdipDeleteGraphics(g);
    }
}

pub fn label(dc: HDC, font: HFONT, s: &str, r: RECT, color: COLORREF, format: DRAW_TEXT_FORMAT) {
    let mut s: Vec<u16> = s.encode_utf16().collect();
    if s.is_empty() {
        return;
    }
    let mut r = r;
    unsafe {
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color);
        DrawTextW(dc, &mut s, &mut r, format | DT_NOPREFIX);
        SelectObject(dc, old);
    }
}

pub const LINE: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0);
pub const MIDDLE: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(LINE.0 | DT_CENTER.0);

/// Paints a window through a memory bitmap so that it does not flicker.
pub fn paint(hwnd: HWND, draw: impl FnOnce(HDC, RECT)) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        let mem = CreateCompatibleDC(Some(dc));
        let bitmap = CreateCompatibleBitmap(dc, r.right.max(1), r.bottom.max(1));
        let old = SelectObject(mem, bitmap.into());
        draw(mem, r);
        let _ = BitBlt(dc, 0, 0, r.right, r.bottom, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem);
        let _ = EndPaint(hwnd, &ps);
    }
}
