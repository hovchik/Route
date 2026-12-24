//! Pages that were visited, and which of them fit what is typed in the address bar. No Windows calls.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

/// More pages than this are forgotten, the ones not visited for longest first.
const KEEP: usize = 5_000;
const DAY: f64 = 86_400.0;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Visit {
    pub url: String,
    pub title: String,
    #[serde(default = "one")]
    pub count: u32,
    /// Seconds since 1970.
    pub at: u64,
}

fn one() -> u32 {
    1
}

/// The address as people read it: without scheme, "www." and the last slash, and with letters instead of codes.
pub fn readable(url: &str) -> String {
    let short = url.split_once("://").map_or(url, |(_, rest)| rest);
    let short = short.strip_prefix("www.").unwrap_or(short);
    let short = short.strip_suffix('/').unwrap_or(short);
    let mut bytes = vec![];
    let mut rest = short.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        let code = after.get(..2).filter(|_| b == b'%').and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match code {
            // Codes of ASCII characters stay, because those have a meaning in addresses.
            Some(c) if c >= 0x80 => { bytes.push(c); rest = &after[2..]; }
            _ => { bytes.push(b); rest = after; }
        }
    }
    // Invisible characters and those that turn the direction of the text could disguise an address.
    String::from_utf8(bytes).ok().filter(|s| s.chars().all(|c| c.is_ascii() || c.is_alphanumeric())).unwrap_or(short.into())
}

/// Whether an address may be kept. Addresses with passwords, sign-in codes and the like are not.
pub fn may_keep(url: &str) -> bool {
    const SECRET: [&str; 12] = ["token", "code", "password", "passwd", "pwd", "secret", "session", "sid", "sig", "signature", "otp", "ticket"];
    let lower = url.to_ascii_lowercase();
    let Some((_, rest)) = lower.split_once("://").filter(|(s, _)| *s == "http" || *s == "https") else { return false };
    let (address, more) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
    let secret = more.split(['?', '#', '&', ';']).filter_map(|p| p.split_once('=')).any(|(key, _)| {
        key.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| SECRET.contains(&word)) || key.ends_with("token") || key.ends_with("key")
    });
    url.len() <= 2_000 && !address.split('/').next().unwrap_or_default().contains('@') && !secret
}

/// Adds a visit at the end of the file, so that several windows can do it at the same time.
pub fn add(file: &Path, visit: &Visit) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let line = serde_json::to_string(visit)? + "\n";
    fs::OpenOptions::new().create(true).append(true).open(file)?.write_all(line.as_bytes())
}

/// Every page once, the latest visited last. Shortens the file when it has grown long.
pub fn load(file: &Path) -> Vec<Visit> {
    let mut data = vec![];
    if fs::File::open(file).and_then(|mut f| f.read_to_end(&mut data)).is_err() {
        return vec![];
    }
    let lines: Vec<Visit> = data.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect();
    let count = lines.len();
    let mut pages: HashMap<String, Visit> = HashMap::new();
    for mut v in lines {
        if let Some(old) = pages.get(&v.url) {
            v.count = v.count.saturating_add(old.count);
            v.at = v.at.max(old.at);
            if v.title.is_empty() {
                v.title.clone_from(&old.title);
            }
        }
        pages.insert(v.url.clone(), v);
    }
    let mut all: Vec<Visit> = pages.into_values().collect();
    all.sort_by_key(|v| v.at);
    all.drain(..all.len().saturating_sub(KEEP));
    if count > KEEP * 2 {
        // shortcut: a visit that another window adds during these milliseconds is lost. Lock the file if that ever matters.
        let short: String = all.iter().filter_map(|v| serde_json::to_string(v).ok()).map(|l| l + "\n").collect();
        let part = file.with_extension("part");
        let _ = fs::write(&part, short).and_then(|_| fs::rename(&part, file));
    }
    all
}

/// The pages that fit best, the best first. Every typed word must be in the address or the title.
pub fn suggest(all: &[Visit], typed: &str, now: u64, most: usize) -> Vec<Visit> {
    let typed = typed.trim().to_lowercase();
    let start = readable(&typed);
    let words: Vec<&str> = start.split_whitespace().collect();
    if words.is_empty() {
        return vec![];
    }
    let mut found: Vec<(u8, f64, String, &Visit)> = all.iter().filter_map(|v| {
        let (address, title) = (readable(&v.url).to_lowercase(), v.title.to_lowercase());
        let begins = |text: &str, word: &str| text.match_indices(word).any(|(i, _)| !text[..i].ends_with(char::is_alphanumeric));
        if !words.iter().all(|w| address.contains(w) || title.contains(w)) {
            return None;
        }
        let fit = if address.starts_with(&start) { 2 } else { words.iter().all(|w| begins(&address, w) || begins(&title, w)) as u8 };
        // Often visited counts, and less the longer ago it was.
        let days = now.saturating_sub(v.at) as f64 / DAY;
        Some((fit, v.count as f64 / (1.0 + days / 7.0), address, v))
    }).collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)).then(b.3.at.cmp(&a.3.at)).then(a.2.len().cmp(&b.2.len())));
    let mut shown: Vec<String> = vec![];
    let mut best = vec![];
    for (_, _, address, v) in found {
        // http and https, with and without "www." look the same.
        if best.len() < most && !shown.contains(&address) {
            shown.push(address);
            best.push(v.clone());
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(url: &str, title: &str, count: u32, at: u64) -> Visit {
        Visit { url: url.into(), title: title.into(), count, at }
    }

    #[test]
    fn best_fitting_pages_come_first() {
        let now = 100 * 86_400;
        let all = [visit("https://news.example/git", "All about git", 90, now), visit("https://github.com/", "GitHub", 5, now),
            visit("https://github.com/old", "Old", 6, now - 80 * 86_400), visit("http://www.github.com", "GitHub", 1, now),
            visit("https://a.example/digits", "Digits", 99, now), visit("https://hy.wikipedia.org/wiki/%D5%80%D5%A1%D5%B5", "Հայ", 1, now)];
        let find = |typed: &str| suggest(&all, typed, now, 6).iter().map(|v| readable(&v.url)).collect::<Vec<_>>();
        assert_eq!(find("git"), ["github.com", "github.com/old", "news.example/git", "a.example/digits"]);
        assert_eq!(find("https://www.GitHub.com/o"), ["github.com/old"]);
        assert_eq!(find("about news"), ["news.example/git"], "words in any order, from address and title");
        assert_eq!(find("հայ"), ["hy.wikipedia.org/wiki/Հայ"]);
        assert!(find("nothing").is_empty() && find("  ").is_empty() && find("https://").is_empty());
        assert_eq!(suggest(&all, "git", now, 2).len(), 2);
    }

    #[test]
    fn addresses_are_readable_but_not_disguised() {
        assert_eq!(readable("https://www.a.com/b%20c/"), "a.com/b%20c");
        assert_eq!(readable("https://a.com/%E2%80%AEgpj.exe"), "a.com/%E2%80%AEgpj.exe");
        assert_eq!(readable("https://a.com/%zz%4"), "a.com/%zz%4");
        assert_eq!(readable("a.com/%Dé"), "a.com/%Dé");
    }

    #[test]
    fn addresses_with_secrets_are_not_kept() {
        for ok in ["https://a.com/", "http://localhost:8080/x?page=2", "https://a.com/search?q=zip+code", "https://a.com/?postcode=1"] {
            assert!(may_keep(ok), "{ok}");
        }
        for no in ["https://me:pw@a.com/", "https://a.com/reset?token=x", "https://a.com/cb?state=1&code=x", "https://a.com/#access_token=x",
            "https://a.com/?api_key=x", "https://a.com/?resetToken=x", "about:blank", "file:///c:/x", "edge://settings"] {
            assert!(!may_keep(no), "{no}");
        }
    }

    #[test]
    fn file_keeps_each_page_once_and_stays_short() {
        let dir = std::env::temp_dir().join(format!("skiff-history-{}", std::process::id()));
        let file = dir.join("history.jsonl");
        add(&file, &visit("https://a.com/", "A", 1, 5)).unwrap();
        fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"{broken\n").unwrap();
        add(&file, &visit("https://b.com/", "B", 1, 6)).unwrap();
        add(&file, &visit("https://a.com/", "", 1, 7)).unwrap();
        assert_eq!(load(&file), [visit("https://b.com/", "B", 1, 6), visit("https://a.com/", "A", 2, 7)]);
        let many: String = (0..KEEP * 2 + 1).map(|i| serde_json::to_string(&visit(&format!("https://c.com/{i}"), "", 1, i as u64 + 10)).unwrap() + "\n").collect();
        fs::write(&file, many).unwrap();
        let all = load(&file);
        assert_eq!((all.len(), all[KEEP - 1].url.as_str()), (KEEP, "https://c.com/10000"));
        assert_eq!(load(&file), all, "the shortened file says the same");
        assert_eq!(fs::read_to_string(&file).unwrap().lines().count(), KEEP);
        fs::remove_dir_all(dir).unwrap();
    }
}
