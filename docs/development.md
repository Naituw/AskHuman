# Development

Engineering notes for contributors. User-facing docs live in [`docs/wiki/`](./wiki); design specs and plans live in [`docs/specs/`](./specs) and [`docs/plans/`](./plans). A code-level architecture overview is in [`overview.md`](./overview.md).

## Prerequisites

- [Rust toolchain](https://rustup.rs) 1.89 or newer (required by the patched rusqlite dependency)
- [pnpm](https://pnpm.io) (Node 20+)
- macOS only: an Xcode SDK is required because some macOS-native pieces are built from Swift via `build.rs`.

## Layout

- `src/` — Vue 3 + Vite + TypeScript frontend. The Vite entry `index.html` lives here, and Vite's `root` is set to `src` (build output goes to the repo-root `dist/`, which Tauri embeds).
- `src-tauri/` — Rust backend (Tauri 2). Produces the single `AskHuman` binary.
- `scripts/` — build/install/release helpers (`install.sh`, `install-windows.cmd`, `publish.sh`, `bump-version.mjs`).
- `packaging/npm/` — npm main package (`askhuman`) and scoped per-platform binary subpackages.

## Develop, build, test

```bash
pnpm install
pnpm tauri dev                                              # Vite + Tauri debug window
pnpm build && cargo build --release \
  --manifest-path src-tauri/Cargo.toml --features custom-protocol   # release (frontend embedded at cargo build time)
cargo test --manifest-path src-tauri/Cargo.toml            # Rust unit tests
```

### UI prototyping (browser-only, no Tauri)

`src/prototype/` hosts standalone HTML entries that run in a plain browser with mock data and
hot reload — no Tauri, no daemon. They share the app's design tokens (`src/styles/*`) and
Markdown renderer, and are **excluded from release builds** (Vite only bundles `src/index.html`).

```bash
pnpm dev
# open http://localhost:5180/prototype/agent-console.html
```

Current prototypes:

- `agent-console.html` — the two-pane Agent console (spec `docs/specs/gui-agent-console.md`).
  This is the visual/interaction baseline for `views/AgentsView.vue` + `views/console/*`.
- `popup-inbox.html` — the mock request inbox (spec `docs/specs/popup-request-inbox.md`).
  Run `./scripts/popup-inbox-demo.sh` for the Vue/Tauri native demo, or add `--auto` for the
  native geometry/state checks. It starts its own Vite server on port 5198 and does not connect
  to the product daemon. Logs are written under `.askhuman-dev/`. The Rust example and prototype
  frontend are excluded from the normal AskHuman binary and release frontend entry.
- `popup-collapse.html` — the collapsible inbox window (spec `docs/specs/popup-inbox-collapse.md`).
  Run `./scripts/popup-collapse-demo.sh` for the native demo (controller window + answer window;
  `--effect blur|glass|solid` picks the window material), or add `--auto` for the native
  geometry/state checks and per-transition frame statistics (`--auto-controls` instead has the
  controller window drive the answer window through its real event channel). It uses its own Vite port 5199 and
  app identity, never connects to the daemon. The animation driver (`ah_collapse_animate`) lives in
  `src-tauri/swift/PopupCollapse.swift` and is part of the product build. Everything that only exists to verify it
  lives in `src-tauri/swift/prototype/PopupCollapseVerify.swift` and is compiled **only** with the `collapse-prototype`
  Cargo feature (`scripts/popup-collapse-demo.sh` passes it; build the example by hand with
  `cargo build --manifest-path src-tauri/Cargo.toml --example popup_collapse_demo --features collapse-prototype`),
  so the product binary carries none of it. Those helpers can screenshot the app's own windows
  (CoreGraphics via `dlsym`, no screen-recording permission needed) and diff regions of two captures; the
  `--auto` run uses that for pixel checks and writes review PNGs to `.askhuman-dev/popup-collapse-shots/`.
  `--video` measures what the display really shows during collapse / expand: a plain backdrop window sits behind the
  answer window while `scripts/popup-collapse-frames.swift` (ScreenCaptureKit, needs the terminal's Screen Recording
  permission) logs every delivered frame's display time and window bounding box into
  `.askhuman-dev/popup-collapse-frames.tsv`; the demo logs per-tick driver timings into the jsonl log. Pick variants and
  interleave them with `ASKHUMAN_DEMO_QUERY="cycles=2&rounds=5&variants=base,ctl-driver,hidden"` (`ctl-*` are plain-window
  reference animations). Frame pacing depends heavily on the machine's momentary WindowServer load, so only compare
  variants that ran interleaved (`rounds`), never one after another. `--burst` captures the app's own window
  (it disturbs the main thread; good for tearing, not for judging smoothness).
  `--auto` and `--auto-controls` run **silently**: the process replaces `-[NSApplication activateIgnoringOtherApps:]`
  with a no-op (`ah_collapse_forbid_activation`) and shows its windows without focusing them, so a scripted run never takes
  the keyboard focus from whoever is working (the user objected to exactly that). Add `--focus` only for the one check
  that needs a real app switch (S15 hands the activation to Finder); `--burst` / `--video` / the interactive mode keep
  the normal active window. Anything that takes the focus must be agreed with the user first. To prove a run is silent,
  poll `lsappinfo front` while it runs: the front app must stay the one you started from.
  `./scripts/popup-collapse-stall-check.sh` (about 10 seconds, a few small windows, no focus taken, no cargo build)
  checks the one thing the demo cannot: that a collapse run still ends by its own deadline when the display never ticks
  (asleep, locked). It compiles the product driver with `src-tauri/swift/verify/main.swift`, which pauses every window
  display link to simulate that; pass an older copy of `PopupCollapse.swift` to see it fail (spec §6.12).
- `popup-session-title.html` — where the Agent session title shows inside the popup (spec
  `docs/specs/popup-session-info.md`). Every cell is an iframe running the **real** `PopupView` against `mockIPC`
  (`sessionTitleMock.ts`). The chosen placement, the title strip (`strip`), now ships in `PopupNavbar`, so that cell is
  the product itself; the rejected placements (`caption|reply|inline`, `SessionTitleFrame.vue`, teleported into the
  real DOM) are the only prototype code, and a cell without `strip` hides the product's strip for comparison. Controls
  cover theme, title length, window width and late arrival; `popup-session-title-frame.html?variant=strip|caption|reply|inline&…`
  renders one window. Pure browser, no Tauri, so the Windows / Linux native title is only drawn as an illustration.
- `popup-reply-menu.html` — the popup footer "Quick reply" menu, the armed away / mute bar and the escalated-request
  banner (spec `docs/specs/special-replies.md` D17–D21, images in `docs/assets/special-replies/`). The **real** `PopupView`
  runs against `mockIPC` (`replyMenuMock.ts`); `ReplyMenuFrame.vue` teleports what the prototype adds into its DOM.
  `?scene=idle|menu|armed-away|armed-mute|escalated&q=1|3` plus `answered=1`, `platform=mac|win`, `theme=light|dark`,
  `w=`, `h=`, `note=`, `away=1`, `hover=`, `later=0`. Not shipped: the product popup has none of these controls yet.
- `mac-away.html` — the Mac away-mode surfaces on a cropped desktop (menu bar, wallpaper): desktop capsule, expanded
  card, the "welcome back" card and the tray menus (spec `special-replies.md` D22–D24).
  `?view=capsule|capsule-pending|card|welcome|tray-on|tray-off|tray-agent&w=&h=&theme=`; `capsule-center` is the same as
  `capsule`, and `banner-over` / `menubar-card` are the two placements that were rejected for the capsule (top right,
  no floating window). `mac-away-board.html?board=hud|tray|place&theme=` lays several of these out on one board (the
  images in `docs/assets/special-replies/` were rendered from it; the capsule's default is top centre, under the notch).
- `console-away.html` — the Agent console baseline with the global away banner (`?variant=banner`), the sidebar glyphs
  and the per-session "AskHuman" pull-down (`?variant=menu`); spec `special-replies.md` D25.
- `settings-away.html` — Settings › General with the "Quick replies" and "Away mode" cards (spec `special-replies.md`
  D26); `?theme=light|dark&focus=1&tab=general`.
- `popup-annotations.html` — message annotations in the popup, rendered by the shipped components: the floating
  "Add annotation" button, the editor, the numbered highlights, the footer "Annotations N" chip and its list (spec
  `docs/specs/message-annotations.md`; the images in `docs/assets/message-annotations/popup-*.jpg` are screenshots of
  this page). The **real** `PopupView` runs against `mockIPC` (`annotationsMock.ts`) inside a fake window
  (`AnnotationsFrame.vue`); nothing on the page is prototype-only UI. `?scene=idle|select|editor|notes|list|edit` plays
  the gestures that reach that state through the real UI (select text, type, click) and every state can also be
  reached by hand. `shape=message|direct|three|files` picks the request (a Message and one question / a direct ask / a
  Message and three questions / a direct ask with two files, whose question is shown as the Message above them), plus `theme=dark`, `platform=win`, `w=`, `h=`. Use `w=420` with a 420 px viewport to
  check the narrowest window, whose footer must keep Send / Next inside it.
- `ios-annotations.html` — a static mock of the same flow on the iPhone answer page, not product code and not a
  screenshot: `?board=flow|direct|bar&cells=1,2`. The `bar` board's widths are estimates; the real ones are measured by
  `AskHumanBarUITests` at 375 pt.
- `popup-note.html` · `popup-note-board.html` · `ios-notes.html` — the design-round prototypes of the "Note" (留言), an
  Agent message that needs no answer (spec `docs/specs/agent-notes.md`; the images in `docs/assets/agent-notes/` were
  rendered from them). The popup pages run the **real** `PopupView` and `InboxSidebar` against `mockIPC`
  (`noteMock.ts`) and draw what the product does not have yet (the note tag, the one primary button, the wake
  confirmation, the list counts) over their DOM (`NoteFrame.vue`, `note.css`).
  `popup-note.html?scene=empty|typed|idle|confirm|locked|list|mini|mini-notes&theme=light|dark&w=&h=` is one window;
  `popup-note-board.html?board=card|list&cols=&theme=` lays the scenes out as iframes. `ios-notes.html?board=flow|more`
  is a static mock of the iPhone states, not product code and not a screenshot. The popup now draws all of this itself
  (`PopupFooter.vue`, `MessageSection.vue`, `InboxSidebar.vue`), so the overlay copies double it up: treat the popup pages
  as the historical baseline of the images, and use the real popup or its vitest suites for current behaviour.
- `popup-todo-actions.html` · `popup-todo-actions-board.html` · `ios-todo-actions.html` — the design-round prototypes
  of complete / delete / add on every todo list of a request page (spec `docs/specs/todo-list-actions.md`; the images in
  `docs/assets/todo-list-actions/` were rendered from them). The popup pages run the real `PopupView` against `mockIPC`
  (`todoActionsMock.ts`) and **inject** the hover buttons and the add row into its DOM (`TodoActionsFrame.vue`); the
  product now draws those itself (`TodoRowActions.vue`, `TodoAddRow.vue`), so the injected copies double them up. Treat
  the pages as the historical baseline of the images, and use the real popup or its vitest suites for current
  behaviour. `ios-todo-actions.html` is a static mock of the iPhone states, not product code.
- `popup-note-group.html` · `ios-note-group.html` — the design-round prototypes of folding one session's notes into one
  list row and one page (spec `docs/specs/agent-note-groups.md`; the images `docs/assets/agent-notes/group-*.jpg` were
  rendered from them). The popup page runs the **real** `PopupView` and `InboxSidebar` against `mockIPC`
  (`notesPageMock.ts`) and **injects** what the product does not have yet (the group row, the card heads, the reply
  slots, the footer hint) into their DOM (`NotesPageFrame.vue`, `requestPageCards.css`).
  `popup-note-group.html?scene=before|page|editing|done|two|mini&theme=light|dark&w=&h=` is one window (`before` is
  today's three rows); `variant=ghost|dock|inline` picks where the reply field sits: `ghost` (a quiet "reply to this"
  row per card) was chosen, `dock` and `inline` (with their `reply` and `pick` scenes) were rejected. `ios-note-group.html?board=flow`
  is a static mock of the iPhone states, not product code and not a screenshot. The desktop group page has shipped, so
  for the popup trust the real window and its vitest suites (the injected copies in `popup-note-group.html` are only the
  baseline of the images); the iPhone page is still only this mock.
- `popup-note-group-live.html` — the same window with **nothing injected**: the real `PopupInboxView` and real cores
  showing one session's notes as the group page (plan `docs/plans/agent-note-groups.md`; backend `requestPageLiveMock.ts`,
  which answers the IPC calls the way the host does, so sending, failing and ending work). Use it to look at the real
  layout in a browser (jsdom has none): `?n=3&long=1&files=1&company=1&theme=dark` (`n` notes of one session, long texts
  so that the page scrolls, two attached files on note 2, another session and a question for company; `wake=2,3` makes
  those notes need a wake). `window.__ng` records the IPC calls (`calls`, `sent`) and can add or end a note (`add`,
  `end`), slow the host down (`latency`), turn a note away (`failing`) or put the session to sleep (`sleeping`).
- `popup-request-page.html` · `ios-note-group.html?board=request` — the design-round prototypes of one page for a
  session's notes **and** the question that follows them (spec `docs/specs/request-page.md`; the images
  `docs/assets/request-page/*.jpg` were rendered from them). The popup page runs the **real** `PopupView` (showing the
  question) and `InboxSidebar` against `mockIPC` (`requestPageMock.ts`) and **injects** what the product does not have
  yet (the note cards, the card heads, the folded row's "+2 留言" tag, the "answer later" button) into their DOM
  (`RequestPageFrame.vue`, `requestPage.css`). `?scene=before|page|editing|ready|mini&theme=light|dark&w=&h=` is one
  window (`before` is today's three rows and the question page alone). The iPhone board is the `request` board of
  `ios-note-group.html` (a static mock, not product code and not a screenshot). Headless Chrome renders both for the
  images, no browser tab needed: `"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" --headless=new
  --hide-scrollbars --force-device-scale-factor=2 --window-size=898,840 --virtual-time-budget=6000
  --screenshot=out.png "http://localhost:5180/prototype/popup-request-page.html?scene=page&w=600&h=800"` (the browser
  window is never narrower than 500 px, so crop the `mini` scene afterwards). The desktop page has shipped, so for the
  popup trust the real window and its vitest suites (the injected copies in `popup-request-page.html` are only the
  baseline of the images); the iPhone board is still only this mock.

**Workflow:** iterate UI ideas on the prototype first (cheap, instant feedback, user can review
in a browser), get the design confirmed, then port to the real views. Keep the prototype in
sync when a design decision changes — it stays the reference for the next iteration round.

### Popup baseline

The baseline harness captures the real popup views in macOS headless Chrome with mocked Tauri IPC.
Each cell writes normalized DOM, element rectangles, scroll metrics, focus and selection, the IPC
sequence, and a viewport PNG. The fixture anchors wall time to a fixed epoch and lets it advance with
the page's monotonic clock so Vue receives bubbling input events. It uses solid window material and
Chrome's reduced-motion preference, stops caret blinking, and parks the pointer outside the viewport.
The PNG is taken before the DOM snapshot: the snapshot's synchronous style and layout reads change which
compositor frame a later screenshot sees, which made the pixels of some cells vary by a few antialiased
values between otherwise identical runs.
Compare captures on the same machine with the same Chrome version.

The matrix has **348 cells**, all 720 CSS px high at DPR 2. The first 312 keep their enumeration and fixture inputs
(a sha256 test pins them), so a capture minus its `inbox.mixed.*` files is still comparable with an older 312-cell capture.

- **160 initial states** span standalone and one-request inbox hosts, light and dark themes, and widths
  of 380, 420, 480, and 600 CSS px. The one-request inbox has no sidebar. The eight forms are `note`,
  `question`, `strict`, `vertical`, `sequential`, `whats-next`, `permission`, and `stop`. All run in
  `zh`, with `en` also run for `note` and `question`.
- **18 static notices** cover `question-escalated`, `question-draft`, `question-dev`,
  `question-dev-profile`, and `confirm-warning` at 420 and 600 px in light theme. The draft-restored
  notice runs in the inbox, which claims saved drafts. The confirmation shows a protected-path edit warning.
- **68 single-request scenario cells** run at 420 and 600 px in Chinese and light theme. `find`,
  `docked`, and `preview` also run in dark theme.
- **66 note-group and multi-request inbox cells** run at 600 and 900 px with sidebars: the 15 group
  scenarios in light and dark theme, the three `list-*` scenarios in light theme only.
- **36 session-page cells** (`inbox.mixed.*`: one session's two notes and a one-question free-text question,
  with another session's question beside them) run in light/English and dark/Chinese variants or in all four
  theme and language pairs: 16 base cells (sidebar 180 px plus a 6 px separator, viewports 566, 606, 666 and
  786 px, i.e. main columns of 380, 420, 480 and 600 px), 8 state cells at 900 px (`editing`, `sending`,
  `cancel-confirm`, `question-init-error`), 4 `mini` cells (the collapsed list at 900 px) and 8
  `multi-sequential-last` / `multi-vertical-last` cells (a two-question form with the last answer typed, at 606
  and 900 px).

Scenario names follow `host.form.theme.width.lang.scenario`. The driver settles the page, sends CDP
keyboard and mouse input, then waits for the target state and for the DOM, scroll, animations, and IPC
to settle. It sets DOM selection ranges for annotation and emits the mocked connection event from the page.

| Scenarios | Captured state |
| --- | --- |
| `find` on `question` and `sequential`, `sequential-q2` | ⌘F and a query matching the message and options, with the sequential form advanced to question 2 |
| `docked`, `choice-picked`, `reply-typed` | A focused draft after scrolling back up into the message, an option plus free text, and a note reply with its send footer |
| `armed`, `annotate`, `annotated`, `cancel-confirm` | An armed away directive from Quick Reply, an open annotation editor, a committed note with its list open, and Cancel's draft confirmation |
| `preview`, `group-preview` | The divider and a DOM preview, using a fixture image for the question and the second note's Markdown file for the group |
| `load`, `error`, `connection`, `submit-error` | Pending and rejected standalone initialization, the standalone updating notice, and a rejected inbox submission |
| `group-2`, `group-3-filled`, `group-find` | A two-note page, a long three-note page with a committed first-card annotation, focused second-card reply and closed third composer, and find marks across cards |
| `group-footer-wake`, `group-footer-typed` | The wake confirmation after finishing a reply, and a finished reply with the send keycap back on the page footer |
| `group-edge-file-only`, `group-edge-quiet-no-tools`, `group-edge-waiting-error` | A note with only a file, a quiet reply row beside no tools, and a waiting reply bubble with a multi-line send error |
| `group-edge-sent`, `group-edge-narrow-preview`, `group-edge-hover-focus` | A card while its send is held (`data-sent`), a 210 px main column beside an open preview, and a hovered, keyboard-focused quiet reply |
| `list-mixed`, `list-hidden-prepared`, `list-collapsed` | A question, two-note group and lone note in the sidebar, an inert hidden successor prepared during a held submission, and the mini list after marking every row for later |
| `editing`, `sending`, `cancel-confirm`, `question-init-error` | A session page with a reply being written, a page whose second send step is held by the host, the whole-page cancel confirmation, and a question form that failed to load |
| `mini`, `multi-sequential-last`, `multi-vertical-last` | The collapsed list that keeps a parked request, and a two-question session page after a real Later on the other request and a real Next, with the last answer typed |

```bash
node scripts/development/popup-baseline.mjs --out /tmp/rp-baseline/candidate
node scripts/development/popup-baseline.mjs --ref HEAD --out /tmp/rp-baseline/reference
node scripts/development/popup-baseline-compare.mjs /tmp/rp-baseline/reference /tmp/rp-baseline/candidate
node scripts/development/popup-baseline-compare.mjs /tmp/rp-baseline/reference /tmp/rp-baseline/candidate --filter inbox.group --kinds pixels,scroll,state
```

Use a fresh directory under `/tmp/rp-baseline/` for each capture. The script starts Vite automatically,
and `--url http://localhost:5180` reuses a running server. Both commands accept a substring `--filter`.
Compare defaults to `dom,rects,scroll,state,pixels`. Missing cells are always reported.
In the expanded `inbox.mixed.*` cells, which carry a keyboard skip link that renumbers ordinal DOM paths, focus is
compared through the recorded semantic address when both captures have one (DOM, rectangles, scroll, selection,
pixels and the ordered IPC stay strict); `--raw-mixed-focus` restores the plain path reading.
`--ref` uses the current fixture and dependencies with the selected revision's product code.
The preview IPC responses select DOM renderers. Native macOS window geometry, PDF/Quick Look surfaces
and input methods require separate verification.

### Note cards in a real browser

`popup-note-group-live.html?verify` is the live prototype with a recorder for what the cards do
(`requestPageLiveVerification.ts`; without `verify` nothing of it is loaded). Parameters: `start=3,90` (the notes
on screen at the start; numbers from 90 up belong to another session, which keeps the sidebar on screen),
`hold=n2` (that note's `popup_init` stays pending until `__ng.releaseReady()`, a member that arrives late),
`holdSubmit=n1` (that note's send never finishes), `controls` (a link in every note, two files on note 2 and a
Todo, so there is something to Tab through) and `paragraphs=40` (a note taller than the scroller). Four scripts
drive it in headless Chrome, start Vite themselves, print one JSON line per step and exit non-zero on the first
failed assertion:

```bash
node scripts/development/popup-note-group-verify-ime.mjs     # real IME composition through arrivals, removals and dock handoffs
node scripts/development/popup-note-group-verify-scroll.mjs  # the reading position through the same events
node scripts/development/popup-note-group-verify-a11y.mjs    # real Tab / Shift+Tab order, AX tree, sending cards
node scripts/development/popup-note-group-verify-motion.mjs  # entry animation frame by frame (--out DIR keeps the frames)
```

The IME script sends CDP `Input.imeSetComposition` and `Input.insertText`, so Chromium's editing pipeline is
real; it does not replace trying a real Chinese input method once in the installed app. The scroll script
checks at most one `scrollTop` correction per layout flush, that each correction restores the reading line, and
that a layout scroll never reaches the user-scroll route. A sidebar that appears in a window that cannot grow
narrows the main column and reflows the text; the scripts keep the sidebar on screen from the start. The a11y
script asserts that Tab and Shift+Tab are exact inverses in the resting states, and checks separately what
happens when keyboard focus leaves an open editor of a non-representative note: it folds, as it always has, so
Shift+Tab lands on the folded reply button. The motion script pauses the entry animations at 0, 120 and 240 ms
and reads every direct root's opacity and transform. None of them can show what VoiceOver says, how
WKWebView paints, or how the native PDF layer behaves; try those in the installed app.

### Session pages in a real browser

The session page (a session's notes and its question on one page) has its own smokes. Each starts Vite, drives the
real `PopupInboxView` and real cores in headless Chrome against a mocked host (the baseline fixture or the live
prototype with `?verify`), prints one JSON line per step and exits non-zero on the first failed assertion:

```bash
node scripts/development/popup-request-page-verify-browser.mjs         # a question arriving after notes and a note arriving after the question: reading position, focus, page declarations to the host
node scripts/development/popup-note-group-verify-scroll.mjs            # the reading position through arrivals and removals
node scripts/development/popup-request-page-cancel-verify-browser.mjs  # whole-page cancel, keep, retry the failed items
node scripts/development/popup-request-page-verify-appearance.mjs      # question card head, tools, palette, fade-in, reduced motion (optional filter, e.g. reduce-entry)
node scripts/development/popup-request-page-verify-footer.mjs          # slow question, key caps, sending lock, per-card annotations, footer geometry (filters: slow, editing, sending, multi, annotations, geometry)
node scripts/development/popup-request-page-verify-input.mjs           # paste destination, Esc order, find hits, refusal prompt
node scripts/development/popup-request-page-verify-drop.mjs            # drop destinations, aim highlight, refusals (optional scenario filter)
node scripts/development/popup-request-page-verify-preview-close.mjs   # closing the attachment preview: the focus goes back to the opener, the page stays where the reader scrolled to (optional filter: question, group)
node scripts/development/popup-request-page-verify-preview-window.mjs  # a window that grows for the preview and shrinks back, as native does it: opening and closing leave the reader's place (optional filter: question, group)
node scripts/development/popup-note-group-verify-motion.mjs            # entry animation frame by frame
node scripts/development/popup-note-group-verify-a11y.mjs              # Tab order, AX tree, skip link (POPUP_A11Y_SHOTS=DIR keeps screenshots)
POPUP_E4_OUT=DIR node scripts/development/popup-request-page-verify-batches.mjs   # outcome matrix of a whole-page send / cancel against a host fixture that releases responses and terminal events separately
node scripts/development/popup-request-page-measure-input.mjs          # typing latency and first paint of a note, a question and both on one page, against written budgets
```

On a logged-in Mac with the Xcode command-line tools, run the WKWebView reading-line check by hand:

```bash
node scripts/development/popup-request-page-wkwebview-reading.mjs
```

It starts Vite and opens a 900 × 720 WKWebView with the live mock, without giving the window keyboard focus. It prints one JSON line with reading-line shifts for question arrival and withdrawal, the oldest note leaving, and a note being appended. A shift larger than 1 CSS px or a timeout makes the command fail. Run it manually outside CI.

The footer geometry run opens each form (standalone, one-request inbox with and without a sidebar, session page)
at main widths of 420, 480, 600 and 655 px in both languages, checks that no footer control leaves the footer's
content box or the window, hits the centre of every control, tabs forward and back, opens the quick-reply menu and the
annotation popover, arms an away directive, submits once with a trusted click and resizes a page 900 → 606 → 900 px
(Submit keeps its key cap, the footer gains a row and the scroller gives up exactly that height); when a footer wraps, its
last row must end at the right inset with only the column gap between neighbours, and a pure-note footer must stay unwrapped.
`POPUP_FOOTER_SHOTS=DIR` keeps the width-ladder screenshots. It is Chromium only: the native window geometry, the
real WKWebView paint and input latency, VoiceOver and a real input method still need the installed app.

### Optional local formatting hook and CI Clippy

Install the local formatting hook with the following command.

```bash
./scripts/install-git-hooks.sh
```

This installs a `pre-commit` hook that runs `cargo fmt --check` for staged changes to
`src-tauri/**/*.rs`. Git LFS hooks keep their separate role.

CI enforces `cargo clippy --all-targets -- -D warnings` on Linux, Windows, and native macOS arm64.
The `dead_code` lint is enforced on macOS only: `main.rs` relaxes it on other targets, where code
reached only through another platform's `cfg` branches would be reported unused. An item that only
Windows or Linux uses carries `#[cfg_attr(target_os = "macos", allow(dead_code))]` so the macOS
build stays quiet; a symbol that no platform calls should be deleted, or gated by `#[cfg(test)]`
when only tests need it.
For local lint feedback, run `node scripts/machine-health.mjs` before Clippy.

```bash
cargo clippy --manifest-path src-tauri/Cargo.toml --jobs 2 --all-targets -- -D warnings
```

Use the same toolchain and target directory for repeat runs so Cargo can reuse its cache.
When checking with a different Rust toolchain, reuse a separate target directory for that
worktree and toolchain.

> `--features custom-protocol` is mandatory for production builds; without it the binary runs in dev mode against the Vite dev URL and shows a blank window.

Build and install locally:

```bash
# macOS / Linux  → installs to ~/.local/bin/AskHuman
# (or <worktree>/.askhuman-dev/bin when Dev Instance is enabled — see below)
./scripts/install.sh

# Build/install the exact production release profile when needed:
./scripts/install.sh --release

# Force production install path even inside an enabled worktree:
./scripts/install.sh --global

# Windows        → installs to %LOCALAPPDATA%\Programs\AskHuman
.\scripts\install-windows.cmd

# Windows exact production profile:
.\scripts\install-windows.cmd -Release
```

The Windows command wrapper works under the default restrictive PowerShell execution policy. The
installer idempotently adds its install directory to the current user's `PATH` and installs a
managed `AskHuman.cmd` launcher in the standard per-user `WindowsApps` command directory. This makes
`AskHuman --version` available immediately even when an Agent installs from a different Windows
session. The uninstaller removes only its managed launcher and install-directory entry.

> Running the GUI popup on Linux needs system WebKitGTK (e.g. `libwebkit2gtk-4.1`). If it's missing and a session-based channel (Telegram / DingTalk / Feishu) is configured, AskHuman automatically uses that channel; if none is available it exits with code 3 to signal graceful degradation.

`install.sh` uses the dedicated `local-install` Cargo profile (`opt-level=0`, 64 codegen units) so
small local edits compile quickly; publishing and CI continue to use the production `release`
profile. The script fingerprints frontend inputs and reuses `dist/` when production inputs and
the built files match the cache. Changes limited to frontend `*.test.*`, `*.spec.*`, or
`*.testkit.*` source files run `vue-tsc` and reuse the bundle. Keep those files out of the
production import graph. The full `pnpm build` type-checks all sources and builds both Vite
outputs. The installer also skips
copy/sign when the built and installed binary state is unchanged (local macOS signing does not
request a network timestamp). After a successful copy it enforces per-profile target budgets with
Cargo-coordinated cleanup: local package artifacts are removed first, while dependency caches are
retained whenever they fit.

One exception to those optimization levels is deliberate: `[profile.release.package]` in
`src-tauri/Cargo.toml` sets `opt-level = 3` for the image-preview crate (`src-tauri/crates/ah-preview`)
and every codec crate beneath it, and `local-install` inherits the list. The preview of a typical
screenshot (decode, Lanczos resize, AV1 encode) takes about 0.3 s with it, about 1.2 s in a plain
`release` build (`opt-level = "z"`) and 5 s or more in a plain `local-install` build (`opt-level = 0`),
and nothing reports a missing entry. When the crate's dependency tree changes (a new codec, a version
bump that adds a transitive crate), derive the list again (`cargo tree -p ah-preview --edges normal`,
without the procedural macros) and measure a preview once. Reasons and measurements:
[`ios-attachment-traffic.md`](specs/ios-attachment-traffic.md) AT20 and §10.3.

The installer builds with `--message-format=json-render-diagnostics` and installs the executable that
cargo reports for the `AskHuman` target (`scripts/cargo-artifact.mjs`). It prints that path
(`编译产物:`) and stops when cargo reports none. A path rebuilt from the repository layout broke as
soon as `CARGO_TARGET_DIR` moved the artifacts (some sandboxes and CI set one): the installer took an
older build from `src-tauri/target` and said nothing. It compares no modification times either,
because cargo leaves the file untouched when nothing changed. The cache log and the budgets below
still assume `src-tauri/target`, so with `CARGO_TARGET_DIR` set they look at an empty directory and
clean nothing.

The budgets are 4 / 6 / 6 / 4 GiB for `local-install` / `dev` / `full-debug` / `release` in the main
checkout and 3 / 5 / 5 / 3 GiB in a linked git worktree, where several copies of `target/` add up.
The Swift speech bridge's Clang/Swift module cache is shared by every profile in
`src-tauri/target/swift-module-cache` (about 250 MiB; it is deleted and rebuilt in about 25 seconds
when it outgrows 768 MiB). Budget cleanups, sweeps, a changed compiler/SDK pair and a stray
`RUSTC_BOOTSTRAP` are appended to `src-tauri/target/askhuman-cache.log` (newest 200 lines); read it
first when a build was unexpectedly cold.

Do not `export` `RUSTC_BOOTSTRAP` or `RUSTFLAGS` in a shell that builds this project. Several build
scripts record `RUSTC_BOOTSTRAP` in their fingerprint, so setting it recompiles most of the
dependency tree (about 120 units) and unsetting it does so again; `RUSTFLAGS` is part of every
unit's fingerprint. `install.sh` unsets `RUSTC_BOOTSTRAP` for its own build and says so. Put such a
variable in front of the one command that needs it instead, for example
`RUSTC_BOOTSTRAP=1 cargo build -Z unstable-options --unit-graph`.

Mind Cargo feature unification when adding macOS dependencies. The `objc2-*` framework crates have
one feature per header and enable all of them by default (about 300 bindings for AppKit), and a
single dependency that leaves the defaults on re-enables them for the whole graph.
`src-tauri/Cargo.toml` therefore turns the defaults off and lists the bindings it uses; if a build
fails with an unresolved `objc2_*` import or a missing method, add that type's feature (named after
its header). `drag` is vendored in `src-tauri/vendor/drag` only so that its own objc2 dependencies
can do the same: its published manifest omits `default-features = false`. Drop the
`[patch.crates-io]` entry and the vendored copy once upstream releases a fixed manifest; the
comments in `Cargo.toml` and in the vendored manifest say exactly what differs.

`src-tauri/vendor/tao` pins Tao 0.35.3 with a macOS window-drag patch. It retains the original
native mouse-down event across WebView IPC instead of relying on `NSApp.currentEvent` or
synthesizing a window-associated event from screen coordinates. This prevents a title-bar click
on a secondary display from producing a drag offset relative to the global origin. Patch scope,
regression command and removal condition are in `vendor/tao/ASKHUMAN-PATCH.md`; the native evidence
and verification limits are in `investigations/popup-titlebar-monitor-jump.md`. Vendoring exposes
the release's existing compiler warnings, which crates.io dependency lint capping normally hides.

On macOS/Linux, installation stages the binary next to the destination, sets permissions, and
finishes macOS signing and verification before atomically replacing the destination. Running MCP,
daemon, and GUI processes keep their original executable inode; overwriting or re-signing that
inode can terminate them with a macOS code-signature error. A signing/verification failure leaves
the installed binary and its saved hash state intact. Symlink entry points are preserved by
replacing their resolved target. MCP caches its executable path at startup so subsequent
`ask`/`whats_next` calls launch the newly installed CLI, including on Linux where resolving a
replaced process image again may return a path ending in ` (deleted)`.

This supports continued questions in the same Agent session across local installs. Existing
questions finish under the old daemon before graceful drain switches to the new build. MCP tool
schemas and code running inside the MCP process itself stay at that process's original version
until the client restarts its MCP connection. Windows installation still follows its separate
executable-lock handling; it is not covered by the Unix atomic replacement behavior.

The script ends by running `AskHuman doctor install --warn-only` with the freshly installed binary.
It prints nothing unless AskHuman copies would fight over the daemon: a different build earlier on
`PATH` than the one just installed, several builds on `PATH`, or a daemon hold already in effect.
Several names for one file count as one copy and are not reported: with `~/.local/bin/AskHuman`
symlinked to the binary inside the npm package, an install writes through the link and every name
runs the same build. See `docs/specs/daemon-graceful-drain.md` D12. A Dev Instance install skips the
`PATH` comparison.

Default dev/test builds retain line tables for file/line backtraces without full debugger local
variable metadata. When full source-level debugger information is needed, use:

```bash
cargo build --manifest-path src-tauri/Cargo.toml --profile full-debug
cargo test --manifest-path src-tauri/Cargo.toml --profile full-debug
```

### Parallel development (Dev Instance / git worktrees)

Multiple agents can develop in separate git worktrees without sharing one daemon or overwriting one binary. Design: [`docs/specs/dev-instance-parallel.md`](./specs/dev-instance-parallel.md). **Agent checklist:** [`docs/agent-worktree-setup.md`](./agent-worktree-setup.md).

```bash
cd /path/to/worktree
AskHuman dev enable                    # or: dev enable --preset <name>
./scripts/install.sh                   # → .askhuman-dev/bin
AskHuman "…"                           # auto re-exec into this instance
```

Default instance config is popup-only and never reads the main keychain. Optional machine-level channel presets live in `~/.askhuman/dev-presets/` with exclusive leases.

A new worktree starts with an empty `src-tauri/target/` and compiles every dependency (several
minutes; its `target/` then grows to several GiB). On macOS/APFS, `./scripts/seed-worktree-target.sh`
seeds it from the main checkout with copy-on-write clones so that the first install compiles only
this project. It is optional and never run by `dev enable`; see the seeding step and its caveats in
[`docs/agent-worktree-setup.md`](./agent-worktree-setup.md).

## Checklist: adding a new IM channel

There is no single `Channel` trait yet — a new channel touches many match arms. Grep an
existing channel (`slack` is the newest and most complete) and mirror every hit. Roughly:

**Rust backend**

- [ ] `src-tauri/src/<channel>/` — client crate-module: API client (`client.rs`; wrap the
  unified request exits with `track()` reporting to `channels::health`), long-connection
  router (`router.rs` / `ws.rs`), watch cards (`watch.rs`), select cards (`select.rs`),
  confirm adapter (`confirm.rs`), markdown conversion if the platform needs it.
- [ ] `src-tauri/src/channels/<channel>.rs` — ask/answer channel adapter (message + file
  delivery, card building, conversation binding), declared in `channels/mod.rs`.
- [ ] `src-tauri/src/config.rs` — `channels.<channel>` config struct + defaults.
- [ ] `src-tauri/src/secrets.rs` — keychain migration/storage for the channel's secrets
  (and update the module doc comment listing managed secrets).
- [ ] `src-tauri/src/autochannel.rs` — channel id/label, auto-activation participation.
- [ ] `src-tauri/src/daemon/runtime/` — `mod.rs` `ensure_<channel>_router` (report/clear
  channel health on connect), plus per-channel arms in `detect.rs`, `watch.rs`,
  `select.rs`, `inbound.rs`.
- [ ] `src-tauri/src/confirm/` — `transport.rs` / `choice_cards.rs` arms.
- [ ] `src-tauri/src/i18n.rs` — channel label + user-visible strings (en/zh).
- [ ] `src-tauri/src/cli/` — `channel_cmd.rs`, `config_cmd.rs`, `cfgio.rs`, `output.rs`,
  `help.rs` mentions; `dev_presets.rs` if dev-instance presets should cover it.

**Frontend**

- [ ] `src/lib/types.ts` — config type mirror; `src/lib/ipc.ts` if a test command exists.
- [ ] `src/views/SettingsView.vue` — channel card (enable switch, credential fields, test
  button, R7 issue banner via `channelIssueText`, "Setup guide" link via
  `CHANNEL_SETUP_DOCS`) **and** entries in the settings search index (`searchIndex`).
- [ ] `src/i18n/zh.ts` + `src/i18n/en.ts` — settings strings.

**Docs**

- [ ] `docs/wiki/<channel>-setup.md` + `.en.md`, linked from both READMEs.
- [ ] `docs/overview-configuration.md` field map; `docs/overview.md` if the repo-wide map
  changes; a spec under `docs/specs/` for non-trivial platform behaviors.

## Checklist: adding a new agent family

`AgentKind` is a closed enum matched in many places. Grep an existing kind (`grok` is the
newest) and mirror every hit. Roughly:

- [ ] `src-tauri/src/agents/mod.rs` — `AgentKind` variant + `as_str`/`label`/`parse`.
- [ ] `src-tauri/src/agents/` — per-kind logic in `detect.rs` (process-chain detection),
  `title.rs`, `transcript_full.rs`, `activity.rs`, `registry.rs`, `report.rs`, `stop.rs`.
- [ ] `src-tauri/src/agents/interject.rs` — decide whether the family supports interjection
  (grok is excluded: no reliable relay channel).
- [ ] `src-tauri/src/integrations/` — `agent_lifecycle.rs` (hook install paths),
  `agent_stop.rs`, `agent_launch.rs` (IM `/new` agent tasks), rules/skills installers.
- [ ] `src-tauri/src/prompts.rs` — interaction-protocol artifact for the family.
- [ ] `src-tauri/src/cli/` — `doctor.rs` readiness checks, `agents_cmd.rs`.
- [ ] `src-tauri/src/app/gui_host.rs` — nothing usually (labels go through
  `AgentKind::label`), but verify tray agent submenu renders the new kind.
- [ ] Frontend: `src/views/SettingsView.vue` integration tab (install docs URL in
  `AGENT_INSTALL_DOCS`, hook/rule cards), `src/i18n/*`, `src/lib/types.ts` if the kind
  appears in typed payloads.
- [ ] Docs: `docs/overview.md` agent integration section, wiki page if setup differs.

## Release

Versions across the repo are kept in sync by `scripts/bump-version.mjs` (writes `Cargo.toml`, `tauri.conf.json`, root `package.json`, the npm main package, and the platform subpackages, including the main package's lock on subpackage versions). The release is built from a tag, and the tag is created only after the release commit has passed CI. The steps below are the ones used since v0.17.2:

1. Start from a clean `main` and run `node scripts/bump-version.mjs X.Y.Z`. The script does not touch `src-tauri/Cargo.lock`: run `cargo update --workspace --offline` so its `humaninloop` entry follows (one line changes), and check that `cargo update --workspace --locked --offline` has nothing left to change.
2. Notes: rely on git-cliff (Conventional Commits, see `AGENTS.md`), or hand-write `docs/release-notes/vX.Y.Z.md`, which the workflow then uses verbatim. Before the notes are final, do the check for managed files that need an Update in [`docs/release-notes/README.md`](./release-notes/README.md).
3. Commit `chore(release): prepare vX.Y.Z` (with the notes file) and push that commit to `main` (`git push origin <sha>:refs/heads/main`). Wait for CI on it to pass (about 20 minutes, `cargo audit` included).
4. Tagging cannot be undone (an npm version cannot be reused), so get the owner's approval once CI is green. Then tag that commit with an annotated tag and push **only that tag**:

   ```bash
   git tag -a vX.Y.Z -m "release: vX.Y.Z" <sha>
   git push origin vX.Y.Z
   ```

   Never run `git push --tags`: the local `ios-testflight-*` baseline tags must not reach the public repository. `scripts/publish.sh` is not part of this flow either: it runs a bare `git push` and does not wait for CI.
5. `.github/workflows/release.yml` (12 to 25 minutes) builds and notarizes the todo-sync helper, compiles the four platform binaries (the macOS ones signed with Developer ID), publishes to npm (platform subpackages first, the main package last; safe to re-run) and creates the GitHub Release.
6. Verify the result. The Release is not a draft and has the four archives plus `SHA256SUMS` (check them), and its body is the notes you wrote. `npm view askhuman version dist-tags` shows the new version as `latest`. The macOS binary from the archive passes `codesign --verify --strict` and reports the new version. A fresh `npm install` can answer 404 for several minutes after publishing (registry and CDN caching): wait instead of republishing.
7. Record the release (flow, run links, what was not verified) in the relevant plan, update `docs/PROGRESS.md`, and push the record with `[skip ci]`.

> Prerequisite: all five npm packages (`askhuman`, `@humaninloop/darwin-arm64`, `@humaninloop/darwin-x64`, `@humaninloop/win32-x64`, `@humaninloop/linux-x64`) must be linked on npmjs.com to GitHub Actions Trusted Publisher (`Naituw/AskHuman`, workflow `release.yml`, `Allow npm publish` enabled, `Environment name` blank). Publishing uses GitHub OIDC (`id-token: write` on the `publish` job with Node 24 / npm ≥ 11.5.1) — no `NPM_TOKEN` secret is required. Pre-release versions (e.g. `0.2.0-rc.1`) are published under the npm dist-tag `next` and marked as a GitHub pre-release.

The release architecture and channel-degradation design are documented in [`docs/plans/release-and-channel-degradation.md`](./plans/release-and-channel-degradation.md).

仅用于统一窗口几何验收：在 popup-only Dev Instance 的空队列重启 Daemon 后，以
`ASKHUMAN_INBOX_LAYOUT_REVIEW=1 AskHuman '测试内容' -q '测试题目'` 启动。本轮窗口顶部
提供反复显示/隐藏 Sidebar 的按钮，走正式几何事务；结束测试后停止测试 Daemon，再正常
启动即可恢复普通流程。此环境变量只在 Dev Instance 生效，不改变正常 Sidebar 生命周期。

原生诊断位于该实例的 `state/popup-canvas-review.jsonl`（窗口、呈现层、WebKit/PDF 坐标）
与 `state/popup-pulse-review.jsonl`（提醒前 WindowServer transform）。它们只查询自身窗口。
使用临时测试 app bundle 时，从 `src-tauri/Info.plist` 合并麦克风/语音用途声明，并给每类
测试窗口独立 bundle ID；不能把生产安装 bin 改为测试签名或符号链接。

三栏几何的独立基础实验使用 `./scripts/pane-foundation-demo.sh`，原生 Vue/Tauri 窗口使用
专用端口 5199；`--auto` 跑坐标、viewport 与输入状态验证。它不连接 Daemon 或读取产品
配置；固定窗口对照和原生扩窗的验证边界见 `docs/investigations/popup-pane-stability.md`。

普通缩放/固定画布交接：`./scripts/pane-resize-demo.sh --auto` 在 5201 端口验证同一 Swift
画布桥的自适应布局、固定分区、原生 PDFView 和输入状态。`--polish` 打开隔离交互 Demo，
包含 mock 请求、附件、未查看标记；不连接 Daemon，不修改产品配置。Demo 样式候选并非
正式实现，最终正式范围见 `docs/specs/popup-request-inbox.md` §16。
