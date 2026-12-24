# Macros, developer tools and new look: design

Approved in chat on 2026-12-24, with "do not store sign-ins".

**Why:** repeat routine web chores (such as a daily report) without doing them by hand, in a browser that looks finished.

## Behaviour
- **Record:** Rec button. Captures clicks, typing, choices, Enter and address/back/forward/reload in one tab. Review, rename, remove steps, name it, save.
- **Schedule:** once, hourly, daily, chosen weekdays. Windows Task Scheduler starts it with Skiff closed while the user is signed in to Windows. Missed runs start when next possible.
- **Run:** in a visible window that does not take focus. Any mismatch (site, element, wording, typed value) stops the run and notifies. It never guesses.
- **Never recorded:** passwords, card details, one-time codes, file uploads, content of embedded frames. They appear as steps that cannot run and must be removed.
- **Flagged:** steps that look like buying, sending or deleting must be confirmed before scheduling.
- **Private windows:** no macros.
- **Developer tools:** menu, F12, Ctrl+Shift+I, Ctrl+Shift+C (inspect), Ctrl+Shift+J (console).
- **Look:** tabs in the title bar, Windows icon font, light/dark/high contrast, one address pill, main menu, new-tab page with macros and recently closed tabs.

## Security rules
- Web messages stay off. The recorder runs in an isolated script world of the recorded tab, only while recording.
- Only events made by the user (`isTrusted`) are recorded.
- A step runs only on the origin it was recorded on.
- Macros are run by id; ids are hex only.
- No website permission or insecure page can be accepted by a running macro.

## Approaches
1. **Engine debugging protocol for record and replay, native controls, Task Scheduler (chosen).** Real input events, nothing running in the background, no web page inside the interface.
2. Page script only: simpler, but sites ignore synthetic clicks and can see the recorder.
3. Web-based interface: easier styling, more memory and attack surface.

## Not included
CAPTCHAs, uploads, private windows, editing typed text, loops or conditions, hover-only menus, native page dialogs.
