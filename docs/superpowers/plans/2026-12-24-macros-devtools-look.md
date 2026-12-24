# Macros, developer tools and new look: plan

**Spec:** ../specs/2026-12-24-macros-devtools-look-design.md
**Stack:** existing Rust + WebView2; new crates `serde`, `serde_json`. Executed in one session, no git repository.

| File | Responsibility |
|---|---|
| `src/macros.rs` | Pure and tested: model, step merging, checks, schedule parsing, task XML |
| `src/recorder.js`, `src/replay.js` | Page side, isolated world |
| `src/automation.rs` | Record and play through the debugging protocol |
| `src/schedule.rs` | Task Scheduler, notification |
| `src/ui.rs` | Theme and drawing |
| `src/panel.rs` | Macros side panel |

1. Spike: isolated binding invisible to page; input in unfocused/minimised window; Ctrl+Shift+J.
2. Model with unit tests: merging, unsupported steps, flags, time parsing, next start, XML escaping.
3. Record + replay + e2e.
4. Schedule + `--macro <id>` + failure notice + e2e, removing test tasks afterwards.
5. Look: frame, tabs, toolbar, menu, new-tab page, themes; screenshots in light and dark.
6. Developer tools.
7. Old and new e2e suites, independent review, README, release build.

**Review focus (each gets an e2e test):** page text changed since recording; signed out; site redirects elsewhere; site tries to fake or read the recording; two elements match the same step.
