//! Macro files, their entries in Windows Task Scheduler, and the notice shown when a scheduled run fails.
//! Each macro is one file, and the result of its last run another, so that a scheduled run and an open
//! window never write to the same file.

use crate::macros::*;
use serde::{Serialize, de::DeserializeOwned};
use std::path::PathBuf;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::HICON;
use windows::core::*;

const FOLDER: &str = "Skiff";

pub fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("Skiff")
}

fn file(id: &str, kind: &str) -> PathBuf {
    data_dir().join("macros").join(format!("{id}{kind}"))
}

fn read<T: DeserializeOwned>(path: PathBuf) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Writes beside the file and swaps it in, so a crash cannot leave half a file.
fn write(path: PathBuf, value: &impl Serialize) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap())?;
    let mut part = path.clone().into_os_string();
    part.push(".part");
    std::fs::write(&part, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(part, path)
}

pub fn now() -> Time {
    let t = unsafe { GetLocalTime() };
    Time { year: t.wYear, month: t.wMonth, day: t.wDay, hour: t.wHour, minute: t.wMinute }
}

/// 0 is Monday.
pub fn weekday() -> usize {
    (unsafe { GetLocalTime() }.wDayOfWeek as usize + 6) % 7
}

pub fn new_id() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{t:x}")
}

pub fn load(id: &str) -> Option<Macro> {
    if !valid_id(id) {
        return None;
    }
    read::<Macro>(file(id, ".json")).filter(|m| m.id == id)
}

pub fn load_all() -> Vec<(Macro, Option<LastRun>)> {
    let Ok(dir) = std::fs::read_dir(data_dir().join("macros")) else { return vec![] };
    let mut all: Vec<_> = dir
        .filter_map(|f| f.ok()?.file_name().to_str()?.strip_suffix(".json").and_then(load))
        .map(|m| { let last = read(file(&m.id, ".run")); (m, last) })
        .collect();
    all.sort_by_key(|(m, _)| m.name.to_lowercase());
    all
}

pub fn set_last(id: &str, error: &str) {
    let _ = write(file(id, ".run"), &LastRun { at: now(), error: error.into() });
}

pub fn save(mut m: Macro) -> std::result::Result<(), String> {
    if m.schedule.as_ref().is_some_and(|s| s.first(now()).is_none()) {
        return Err("That time has already passed. Choose a later one.".into());
    }
    let old = load(&m.id);
    m.exe = std::env::current_exe().map_or(String::new(), |p| p.to_string_lossy().into());
    write(file(&m.id, ".json"), &m).map_err(|e| format!("The macro could not be saved.\n\n{e}"))?;
    let done = match task_xml(&m, &m.exe, now()) {
        Some(xml) => register(&m.id, &xml),
        None => unregister(&m.id),
    };
    if let Err(e) = done {
        // What Windows still has is the old schedule, so that is what the file must say.
        (m.schedule, m.exe) = old.map_or((None, m.exe), |o| (o.schedule, o.exe));
        let _ = write(file(&m.id, ".json"), &m);
        return Err(format!("The macro is saved, but Windows did not accept the change to its schedule.\n\n{e}"));
    }
    Ok(())
}

pub fn delete(id: &str) -> std::result::Result<(), String> {
    unregister(id).map_err(|e| format!("Windows could not remove the schedule, so the macro was kept.\n\n{e}"))?;
    std::fs::remove_file(file(id, ".json")).map_err(|e| format!("The macro could not be deleted.\n\n{e}"))?;
    let _ = std::fs::remove_file(file(id, ".run"));
    Ok(())
}

/// Schedules hold the path of the program, so they are renewed when it has moved.
pub fn follow_moved_program() {
    let Ok(exe) = std::env::current_exe() else { return };
    for (m, _) in load_all() {
        if m.schedule.as_ref().is_some_and(|s| s.first(now()).is_some())
            && exe != PathBuf::from(&m.exe) && !PathBuf::from(&m.exe).exists()
        {
            let _ = save(m);
        }
    }
}

fn scheduler() -> Result<ITaskService> {
    let none = VARIANT::default();
    unsafe {
        let s: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        s.Connect(&none, &none, &none, &none)?;
        Ok(s)
    }
}

fn register(id: &str, xml: &str) -> Result<()> {
    let none = VARIANT::default();
    unsafe {
        let s = scheduler()?;
        let folder = match s.GetFolder(&BSTR::from(format!("\\{FOLDER}"))) {
            Ok(f) => f,
            Err(_) => s.GetFolder(&BSTR::from("\\"))?.CreateFolder(&BSTR::from(FOLDER), &none)?,
        };
        folder.RegisterTask(&BSTR::from(id), &BSTR::from(xml), TASK_CREATE_OR_UPDATE.0, &none, &none,
            TASK_LOGON_INTERACTIVE_TOKEN, &none)?;
    }
    Ok(())
}

fn unregister(id: &str) -> Result<()> {
    let gone = |e: &Error| [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].iter().any(|c| e.code() == c.to_hresult());
    let removed = unsafe {
        scheduler()?.GetFolder(&BSTR::from(format!("\\{FOLDER}"))).and_then(|f| f.DeleteTask(&BSTR::from(id), 0))
    };
    match removed {
        Err(e) if !gone(&e) => Err(e),
        _ => Ok(()),
    }
}

/// Shows a Windows notification. Clicks and dismissal arrive at `hwnd` as `message`.
pub fn notify(hwnd: HWND, message: u32, icon: HICON, title: &str, text: &str) -> bool {
    let mut n = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_INFO | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: message,
        hIcon: icon,
        dwInfoFlags: NIIF_WARNING,
        ..Default::default()
    };
    let put = |to: &mut [u16], s: &str| {
        let end = to.len() - 1;
        for (to, from) in to[..end].iter_mut().zip(s.encode_utf16()) { *to = from }
    };
    put(&mut n.szTip, "Skiff");
    put(&mut n.szInfoTitle, title);
    put(&mut n.szInfo, text);
    unsafe { Shell_NotifyIconW(NIM_ADD, &n) }.as_bool()
}

/// Shows the Windows file dialog. Empty if the user takes nothing.
pub fn choose_files(owner: HWND, many: bool) -> Vec<String> {
    let choose = || unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | if many { FOS_ALLOWMULTISELECT } else { Default::default() })?;
        dialog.Show(Some(owner))?;
        let items = dialog.GetResults()?;
        (0..items.GetCount()?).map(|i| {
            let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = name.to_string();
            CoTaskMemFree(Some(name.0 as _));
            Ok(path?)
        }).collect::<Result<Vec<String>>>()
    };
    choose().unwrap_or_default()
}

pub fn remove_notice(hwnd: HWND) {
    let n = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() };
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &n) };
}
