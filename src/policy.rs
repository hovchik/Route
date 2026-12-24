//! Decisions with no Windows calls in them, so they can be tested directly.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

pub const SEARCH: &str = "https://duckduckgo.com/?q=";
pub const SLEEP_AFTER: Duration = Duration::from_secs(60);
pub const UNLOAD_AFTER: Duration = Duration::from_secs(30 * 60);

/// Turns address bar text into a URL. Bare hosts become `http://` so that they go
/// through the same HTTPS-first upgrade and fallback as links do.
pub fn resolve_input(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if ["http://", "https://", "file://"].iter().any(|s| lower.starts_with(s)) || lower == "about:blank" {
        return Some(text.to_string());
    }
    if looks_like_host(text) {
        return Some(format!("http://{text}"));
    }
    let mut url = String::from(SEARCH);
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => url.push(b as char),
            b' ' => url.push('+'),
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    Some(url)
}

fn looks_like_host(text: &str) -> bool {
    if text.contains(char::is_whitespace) {
        return false;
    }
    let authority = text.split(['/', '?', '#']).next().unwrap_or("");
    let (host, has_port) = split_port(authority);
    if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return v6.parse::<Ipv6Addr>().is_ok();
    }
    let valid = !host.is_empty()
        && host.split('.').all(|l| !l.is_empty())
        && host.chars().all(|c| c.is_alphanumeric() || "-._".contains(c));
    let last = host.rsplit('.').next().unwrap_or("");
    valid
        && (has_port
            || host.eq_ignore_ascii_case("localhost")
            || host.parse::<Ipv4Addr>().is_ok()
            || (host.contains('.') && last.chars().any(char::is_alphabetic)))
}

fn split_port(authority: &str) -> (&str, bool) {
    match authority.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() => (host, true),
        _ => (authority, false),
    }
}

/// Host of a URL that the engine has already canonicalised.
pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or("", |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    split_port(authority.rsplit('@').next().unwrap_or("")).0
}

pub fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
        || host == "[::1]"
}

#[derive(Debug, PartialEq)]
pub enum HttpAction {
    Allow,
    Upgrade(String),
    Warn,
}

/// HTTPS-first. `tried` holds the http URLs already upgraded in this navigation chain: seeing a
/// host again means the server sent us back to http, so retrying would loop.
pub fn http_action(url: &str, tried: &[String], allowed: impl Fn(&str) -> bool) -> HttpAction {
    let Some(rest) = url.strip_prefix("http://") else {
        return HttpAction::Allow;
    };
    let host = host_of(url);
    if is_loopback(host) || allowed(host) {
        HttpAction::Allow
    } else if tried.iter().any(|t| host_of(t) == host) {
        HttpAction::Warn
    } else {
        HttpAction::Upgrade(format!("https://{rest}"))
    }
}

#[derive(Debug, PartialEq)]
pub enum TabAction {
    Keep,
    Sleep,
    Unload,
}

/// `busy` is audio, camera, microphone or a download. `dirty` is unsaved input that a reload would lose.
pub fn tab_action(idle: Duration, asleep: bool, busy: bool, dirty: bool) -> TabAction {
    if busy {
        TabAction::Keep
    } else if asleep && !dirty && idle >= UNLOAD_AFTER {
        TabAction::Unload
    } else if !asleep && idle >= SLEEP_AFTER {
        TabAction::Sleep
    } else {
        TabAction::Keep
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Command {
    NewTab,
    CloseTab,
    ReopenTab,
    NextTab,
    PrevTab,
    /// 0-based; `usize::MAX` is the last tab.
    GoToTab(usize),
    Address,
    SwitchPane,
    Back,
    Forward,
    Reload,
    NewWindow,
    PrivateWindow,
    Downloads,
    ClearData,
    Fullscreen,
    Macros,
    Record,
    Menu,
    DevTools,
    Inspect,
    Console,
    Lab,
    ConnectAi,
}

pub fn command_for(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<Command> {
    use Command::*;
    Some(match (ctrl, shift, alt, vk) {
        (true, false, false, 0x54) => NewTab,                       // Ctrl+T
        (true, false, false, 0x57 | 0x73) => CloseTab,              // Ctrl+W, Ctrl+F4
        (true, true, false, 0x54) => ReopenTab,                     // Ctrl+Shift+T
        (true, false, false, 0x09 | 0x22) => NextTab,               // Ctrl+Tab, Ctrl+PageDown
        (true, true, false, 0x09) | (true, false, false, 0x21) => PrevTab,
        (true, false, false, 0x39) => GoToTab(usize::MAX),          // Ctrl+9
        (true, false, false, 0x31..=0x38) => GoToTab(vk as usize - 0x31),
        (true, false, false, 0x4C) | (false, false, true, 0x44) => Address, // Ctrl+L, Alt+D
        (false, false, false, 0x75) => SwitchPane,                  // F6
        (false, false, true, 0x25) => Back,                         // Alt+Left
        (false, false, true, 0x27) => Forward,                      // Alt+Right
        (true, false, false, 0x52) | (false, false, false, 0x74) => Reload, // Ctrl+R, F5
        (true, false, false, 0x4E) => NewWindow,                    // Ctrl+N
        (true, true, false, 0x4E) => PrivateWindow,                 // Ctrl+Shift+N
        (true, false, false, 0x4A) => Downloads,                    // Ctrl+J
        (true, true, false, 0x2E) => ClearData,                     // Ctrl+Shift+Delete
        (false, false, false, 0x7A) => Fullscreen,                  // F11
        (true, true, false, 0x4D) => Macros,                        // Ctrl+Shift+M
        (false, false, true, 0x46) => Menu,                         // Alt+F
        (false, false, false, 0x7B) | (true, true, false, 0x49) => DevTools, // F12, Ctrl+Shift+I
        (true, true, false, 0x43) => Inspect,                       // Ctrl+Shift+C
        (true, true, false, 0x4A) => Console,                       // Ctrl+Shift+J
        (true, true, false, 0x4C) => Lab,                           // Ctrl+Shift+L
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> String {
        resolve_input(s).unwrap()
    }

    #[test]
    fn hosts_and_urls_are_opened() {
        assert_eq!(r(" example.com/a?b "), "http://example.com/a?b");
        assert_eq!(r("https://x.y"), "https://x.y");
        assert_eq!(r("localhost:3000"), "http://localhost:3000");
        assert_eq!(r("router:8080/x"), "http://router:8080/x");
        assert_eq!(r("192.168.1.1"), "http://192.168.1.1");
        assert_eq!(r("[::1]:80"), "http://[::1]:80");
        assert_eq!(r("пример.рф"), "http://пример.рф");
        assert_eq!(resolve_input("  "), None);
    }

    #[test]
    fn everything_else_is_searched() {
        for s in ["rust", "what is 1.5?", "3.14", "a..b", "me@example.com", "google.com@evil.com",
                  "javascript:alert(1)", "data:text/html,x", "edge://settings", "a.com b.com"] {
            assert!(r(s).starts_with(SEARCH), "{s}");
        }
        assert_eq!(r("a&b c é"), format!("{SEARCH}a%26b+c+%C3%A9"));
    }

    #[test]
    fn host_ignores_userinfo_port_and_path() {
        assert_eq!(host_of("http://good.com@evil.com:81/a@b"), "evil.com");
        assert_eq!(host_of("http://[::1]:80/"), "[::1]");
        assert_eq!(host_of("http://[::1]/"), "[::1]");
        assert_eq!(host_of("http://a.com?x=@b.com"), "a.com");
        assert_eq!(host_of("about:blank"), "");
    }

    #[test]
    fn http_is_upgraded_once_then_warned() {
        let no = |_: &str| false;
        let act = |u: &str, t: &[&str]| http_action(u, &t.iter().map(|s| s.to_string()).collect::<Vec<_>>(), no);
        assert_eq!(act("http://a.com/x", &[]), HttpAction::Upgrade("https://a.com/x".into()));
        assert_eq!(act("http://a.com/y", &["http://a.com/x"]), HttpAction::Warn);
        // a -> b -> a must not loop
        assert_eq!(act("http://a.com/", &["http://a.com/", "http://b.com/"]), HttpAction::Warn);
        assert_eq!(act("https://a.com/", &[]), HttpAction::Allow);
        assert_eq!(act("http://127.0.0.1:3000/", &[]), HttpAction::Allow);
        assert_eq!(act("http://[::1]:3000/", &[]), HttpAction::Allow);
        // Look-alikes of loopback are not loopback.
        assert!(matches!(act("http://127.0.0.1.evil.com/", &[]), HttpAction::Upgrade(_)));
        assert!(matches!(act("http://localhost@evil.com/", &[]), HttpAction::Upgrade(_)));
        assert!(matches!(act("http://192.168.1.1/", &[]), HttpAction::Upgrade(_)));
        assert_eq!(http_action("http://a.com/", &[], |h| h == "a.com"), HttpAction::Allow);
    }

    #[test]
    fn tabs_sleep_then_unload_but_never_lose_work() {
        let s = Duration::from_secs;
        assert_eq!(tab_action(s(59), false, false, false), TabAction::Keep);
        assert_eq!(tab_action(s(60), false, false, false), TabAction::Sleep);
        assert_eq!(tab_action(s(60), true, false, false), TabAction::Keep);
        assert_eq!(tab_action(UNLOAD_AFTER, true, false, false), TabAction::Unload);
        assert_eq!(tab_action(UNLOAD_AFTER, true, false, true), TabAction::Keep);
        assert_eq!(tab_action(UNLOAD_AFTER, false, true, false), TabAction::Keep);
        // Never unload a tab whose input was not checked by going to sleep first.
        assert_eq!(tab_action(UNLOAD_AFTER, false, false, false), TabAction::Sleep);
    }

    #[test]
    fn altgr_typing_is_not_a_shortcut() {
        assert_eq!(command_for(0x4C, true, false, true), None);
        assert_eq!(command_for(0x39, true, false, false), Some(Command::GoToTab(usize::MAX)));
        assert_eq!(command_for(0x54, true, true, false), Some(Command::ReopenTab));
    }
}
