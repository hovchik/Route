# Skiff

A small Windows browser in Rust that can record what you do on a website and repeat it on a schedule, with
developer tools that build on those recordings. AI apps such as Claude and Codex can use it while you watch.
The window, tabs and toolbar are native Windows controls. Pages run in
Microsoft Edge WebView2, so they get Chromium's compatibility, sandbox and automatic security updates.

## Build and run

Needs Rust, the Visual Studio C++ tools and the WebView2 Runtime (included with Windows 11).

    cargo test
    cargo build --release
    target\release\skiff.exe [--private] [--macros] [address]
    target\release\skiff.exe --mcp            for AI apps, see below
    target\release\skiff.exe --macro <id>     run one macro and close, as the scheduler does

The setup program is made with [Inno Setup 6](https://jrsoftware.org/isinfo.php), after the release build:

    & "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer\skiff.iss

It writes `dist\skiff-setup-<version>.exe`, which installs Skiff for the current user, without administrator
rights. Uninstalling removes the schedules of that copy, and asks before it deletes macros and browsing data.
The files are not signed, so Windows may warn before running them.

## Behaviour

| Area | What it does |
|---|---|
| HTTPS first | `http` pages are retried over `https`. If that fails, you are asked, and nothing is sent over `http` before you accept. Your answer lasts until the window closes. Only this PC's own addresses (`localhost`) are exempt. |
| Certificates | Invalid certificates are always blocked, with no way to click through. |
| Permissions | The engine asks. Camera, microphone and location are asked every time and never remembered. |
| Popups | Blocked unless you clicked something. |
| Privacy | Strict tracking prevention. Crash dumps stay on this PC. SmartScreen is on, which means the engine checks sites and downloads with Microsoft. |
| Private window | Uses the engine's InPrivate mode. |
| Tabs | After 1 minute in the background a tab sleeps. After 30 minutes it is unloaded and reloads when opened. Tabs with audio, a call or a download stay awake. Tabs with typed text are never unloaded. |
| Address bar | Remembers the pages you visit and suggests them while you type, by words of the address or the title. Down and Up choose, Enter opens. Kept only on this PC, at most 5,000 pages. Not remembered: private windows, windows of AI apps, macro runs, pages that failed, and addresses that seem to hold a password or code. "Delete browsing data" removes them all. |
| Search | DuckDuckGo (`SEARCH` in `src/policy.rs`). |

Data is stored in `%LOCALAPPDATA%\Skiff`.

## Macros

Press the record button, use the site as usual, and press it again to stop. Then name the macro, check its steps
and choose when it runs: only by hand, once, every hour, every day or on chosen days.

- **Scheduled runs** are started by Windows Task Scheduler (folder `Skiff`), also when Skiff is closed, as long as
  you are signed in to Windows. A run missed while the PC was off starts when it is next possible. The run opens
  a window behind your other windows.
- **It stops instead of guessing.** A step runs only on the site it was recorded on, and only if the element still
  has the same words (and the same row, when several look alike). Otherwise the run stops, and Windows shows a notification with the reason.
- **Sign-ins are not stored.** Passwords, card details and one-time codes are not recorded. Macros use the sites
  you are signed in to in Skiff. Detection relies on how the site marks its fields, so check the steps before saving.
- **Other typed text is stored** as plain text in the macro's file, under your Windows account.
- **Steps that may buy, send or delete** are marked, and need your confirmation before scheduling. This is a hint
  based on English words and form types, not a guarantee.
- **CAPTCHAs need you.** Skiff does not solve them. The run pauses, Windows shows a notification, and the run goes on
  when you have solved it. After 30 minutes without you it stops.
- **File uploads** use the same file from the same place each time. While recording, Skiff shows its own file dialog.
- **Embedded pages** work, and are checked like the page itself, including which sites they are embedded in.
- **Menus that open under the mouse** are opened again by moving the mouse where it was.
- **Private windows** can record and run macros. The macro itself is saved on this PC. One recorded in a private window
  always runs in one.
- **Not possible:** drag and drop, choosing folders, page pop-up questions and sandboxed embedded pages.

While a tab is recorded or run, links for new tabs open in the same tab, and site permissions are refused in runs.

## AI apps

Claude, Codex and other apps that support [MCP](https://modelcontextprotocol.io) can use a Skiff window. They run under
the account you are signed in to there, so Skiff needs no key. Connect one by running its line once in a terminal. The
menu entry "Connect an AI app" shows them with the right path:

    claude mcp add --scope user skiff -- "C:\path\to\skiff.exe" --mcp
    codex mcp add skiff -- "C:\path\to\skiff.exe" --mcp

Then ask the app to do something in Skiff. It can open pages, read them, click, type, choose, take pictures and list errors
of the page. A window opens at its first action, and the panel beside the page lists everything it does.

- **You stay in charge.** Pause stops the app and gives you the page. Continue lets it go on. Closing the window ends the connection.
- **It asks first** before clicks and forms that look like buying, sending or deleting. This is a hint based on English
  words and form types, not a guarantee. "Always allow on this site" lasts until the window closes.
- **Only you** can fill in passwords, card details and codes, solve CAPTCHAs, choose files, download, and answer Yes to
  questions of a page. Press Pause to do so.
- **Its own sign-ins.** The window does not share cookies and sign-ins with your other windows. What you sign in to there
  stays signed in for all AI apps you connect.
- **No open door.** Skiff talks only to the app that started it and opens no port.
- **What the app reads leaves this PC.** The text and pictures of the pages go to the company behind the app.
- **Pages can try to mislead an AI** with text written for it. Skiff marks page text as content, but cannot prevent this.
  Do not sign in there to accounts you would not let the app use.

## Lab

Four developer tools beside the page (Ctrl+Shift+L). They add to the engine's own tools (F12), which apps cannot extend.

- **Live code:** CSS shows in the page while you type. JavaScript runs when you pause, by default in a freshly loaded
  page. Choose a macro to bring the page back to the same spot first. The code belongs to the tab in front, is not put
  into other sites, and is not saved when you close the window.
- **Break test:** replays a macro and breaks one thing each time: a request of a script fails, it takes 4 seconds
  longer, or a click is a double click. The list says which ones the page handled badly. It tries at most 8 requests
  and 8 clicks.
- **Data trail:** enter a value you will type, and see which requests, cookies and storage hold it, and which other
  sites get it. It also finds the value as Base64, hex, MD5, SHA-1 and SHA-256.
- **Twin run:** runs a macro on its own site and on another copy of it, such as the local and the live one, and lists
  the differences in text, requests, errors and speed.

What to know before relying on them:

- **Replays are real** clicks and submissions. Break test and Twin run ask first for sites that are not on this PC. All
  tools ask before replaying steps that look like buying, sending or deleting, with the same limits as in macros.
- **Runs are not reset.** What one run saves on the server, in cookies or in storage is there in the next one.
- **Verdicts are hints.** Break test compares the visible text, requests and errors with a normal run. Numbers in
  texts are ignored, so a wrong total is not noticed. Twin run takes a part of an address
  that is only a number for an id, and ignores which number it is.
- **Data trail misses** values the site encrypts, compresses or changes, texts longer than a million characters,
  and what service workers, web workers and IndexedDB hold. Not finding a value is no proof that it stays on the site.
- In a private window, the Lab runs macros in that window, with its sign-ins.
- Live code and the text comparison do not reach into embedded pages.

## Shortcuts

| Keys | Action |
|---|---|
| Ctrl+T / Ctrl+W / Ctrl+Shift+T | New tab / close / reopen |
| Ctrl+Tab, Ctrl+1 to 8, Ctrl+9 | Next tab, go to tab, last tab |
| Ctrl+L, F6 | Address bar, switch between address bar and page |
| Ctrl+N / Ctrl+Shift+N | New window / private window |
| Ctrl+J | Downloads |
| Ctrl+Shift+Delete | Delete browsing data |
| Ctrl+Shift+M | Macros |
| Ctrl+Shift+L | Lab |
| F12, Ctrl+Shift+I | Developer tools |
| Ctrl+Shift+C / Ctrl+Shift+J | Inspect an element / console |
| Alt+F | Menu |
| F11 | Full screen |

Find, print, zoom and reload use the usual Edge shortcuts.

## Design

WebView2 was chosen over Servo (many sites break) and a Chromium fork (security patches would be ours to ship).

- `src/policy.rs`: every browsing decision that can be made without Windows, with tests.
- `src/history.rs`: visited pages and which ones are suggested, with tests. `src/suggest.rs`: the list under the address bar.
- `src/macros.rs`: what a macro is and when it runs, with tests.
- `src/engine.rs`: talks to the page and the pages embedded in it.
- `src/automation.rs`, `src/recorder.js`, `src/replay.js`, `src/page.js`: recording and running.
- `src/tools.rs`: the Lab. `src/lab.rs`: what its results mean, with tests.
- `src/ai.rs`, `src/ai.js`: what AI apps can do. `src/mcp.rs`: the protocol they speak, with tests.
- `src/store.rs`: macro files, Task Scheduler and notifications.
- `src/main.rs`: the window and the engine. `src/panel.rs`: the side panel and new-tab page. `src/ui.rs`: drawing.

Recording and replay use the engine's debugging protocol. The recorder lives in a separate script world of the
recorded tab, which its pages cannot see, and only while recording. Replayed clicks and typing are real input.

`http` is blocked in two places on purpose: cancelling a navigation does not stop its first request from being
sent, so a request filter stops that as well.

Not included: sync, extensions, password manager, bookmarks and session restore.

Only Windows is supported. The window, the scheduler and the engine (WebView2) exist only there, so macOS and Linux
would need their own versions of everything except `src/policy.rs`, `src/history.rs`, `src/macros.rs`, `src/lab.rs` and `src/mcp.rs`.
