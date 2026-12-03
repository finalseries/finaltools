# 01-launcher: design as built

This is how the launcher module is built from `specs/01-launcher.md`. It names requirements (REQ, PERF, WIN)
and vectors (M-01, R-04 and so on) by the ids the spec gives them. Questions the spec does not answer are in
`specs/GAPS.md`; this document describes where the code stops on each of them but does not repeat their ids.

Inputs: `specs/`, this repository, the crates in `Cargo.lock`, and reference documentation for the Windows API
and for those crates.

## 1. Shape

One Cargo workspace, three packages, four direct dependencies.

| Package | What it holds | Depends on |
| --- | --- | --- |
| `finaltools` (root, the executable) | single-instance check, wiring, thread start-up, the message loop | the two crates below |
| `crates/ft-launcher-core` | every decision that needs no operating-system call: text folding, readings, name analysis, the matcher, ranking and learning, catalog building and dedupe, source filters, user items and aliases, settings, pinned and recent lists, placement geometry, layout, the session state machine, file formats. `#![forbid(unsafe_code)]`. Builds and tests on any OS | `pinyin`, `serde`, `serde_json` |
| `crates/ft-launcher-win` | everything that calls Windows: window, input box, drawing, hotkey, monitors, shortcut and packaged-app sources, change watching, icons, launching, context menu, storage, single instance. Test helpers and the spikes are its `examples/` | `ft-launcher-core`, `windows` |

Internal path dependencies carry `version = "0.0.0"`, because `deny.toml` denies wildcard versions. The
workspace uses resolver 3 and `rust-version = "1.85"`, the toolchain the gate runs.

## 2. Data

- **Entry identity.** An `EntryKey` is a string that survives rescans and restarts: the resolved target path
  plus folded display name for a shortcut, the URL plus folded name for an app-protocol shortcut, the
  application id for a packaged app, the path for a user-added item. Pins, recents, history and aliases refer to
  entries by this key. A result row holds the entry itself (shared with the snapshot), never an index that a
  newer snapshot could invalidate.
- **Path identity.** `PathKey` is a pure string form of a Windows path: separators unified, `.` and `..`
  resolved, repeated and trailing separators dropped, a verbatim prefix removed, letters upper-cased one by one.
  It decides REQ-24 "same target" (SRC-12) without touching the disk.
- **Catalog.** Each source scan returns raw items. A `CatalogBuilder`, owned by one indexer thread, keeps the
  last good items per source; a failed or timed-out scan keeps the previous ones (REQ-27). Each build filters
  (REQ-21, REQ-22), dedupes (REQ-24), analyses names and publishes an immutable `Arc<CatalogSnapshot>`. The UI
  thread only ever reads a snapshot.
- **Dedupe.** Items group by (folded display name, target identity). One entry per group, chosen by source
  order and then path, so the choice is the same every time. Entries that share a folded name but not a target
  get a detail line (the path) so the user can tell them apart (SRC-11). When grouped shortcuts differ in
  arguments or start directory, the code stops at an open question.
- **User data.** User items, aliases, the pinned list (its order is the display order), the recent list (most
  recent first, no duplicates), usage history, and the remembered position. History counts successful opens
  per (folded query, entry) and in total, with a logical clock for "most recent". History is not capped:
  dropping a pair would change the order of a query the user did not touch (REQ-56).
- **Settings.** Hotkey, summon position, input retention, search local apps, show recents, pinned and recent
  limits (REQ-60). Changes apply without a restart.

Files are JSON with a version field, in a data folder that defaults to the per-user local application data
folder and can be overridden on the command line (tests always override it). A file that does not parse is
set aside and replaced by defaults; start-up never fails on it.

## 3. Matching and ranking

**Folding (REQ-41).** The full-width forms U+FF01 to U+FF5E map to U+0021 to U+007E and U+3000 to a space;
then lower case. The query also drops all white space. Nothing else is folded, so symbols count literally
(REQ-49).

**Units.** A name is analysed once into units, each pointing back at the displayed character it came from:
literal characters, Han characters with their readings, and separators (white space, skippable for REQ-48).
An English word starts at the first unit, after white space or punctuation, and at a change between Han and
non-Han text. A lower-to-upper change or a letter-digit change does not start a word; that is an open
question, and the search stops on it only when counting such a change as a word start would change that
entry's match.

**Readings.** Each Han unit holds its readings without tones and records where the common one came from: the
character has a single reading; a word table names it; or the character has several readings and no word
entry. The word table holds exactly the two words the vectors fix: 银行 (yin, hang) and 音乐 (yin, yue). The
per-character data lists 行 as xing first and 乐 as le first, which is why the word table exists (checked in
`crates/ft-launcher-core/tests/reading_data.rs`). Every listed reading stays matchable; the table only says
which one is common.

**The match.** One left-to-right path over the units that consumes the whole query. A literal unit consumes
its own character. A Han unit consumes the character itself, a whole reading, or the first letter of a
reading. A partial syllable is accepted at the last unit the query consumes, wherever that unit is in the
name, so typing a reading one letter at a time never loses an entry the full reading matches. Initials of
English words take a jump from one word start to the next. A match through word initials or readings starts
at the first unit of the name and nowhere else; leading text of another script is not skipped (so `y` does not
find 网易云音乐 and `yy` does not find QQ音乐). The code owner gave this answer on 2026-12-03; it waits for the
spec amendment. A purely literal match may start anywhere (REQ-42). No step goes backwards or skips a unit outside the jump rule, so reordered input does not match (REQ-50). There is
no length limit on names or queries; the work is sized from the actual lengths.

**Highlights (REQ-51).** Every consuming step records its displayed character. Jumps and skipped separators
record nothing. An alias hit shows the alias on the second line with its own highlights (REQ-34). One entry
gives one row however many of its names match (REQ-33).

**Tiers (REQ-55).** `Exact`: the name equals the query after folding. `Prefix`: a match from the first unit
without a jump. `InitialsFromStart`: from the first unit with jumps. `Inner`: a literal match starting later. A whole-name match
that needs removed spaces or readings is its own class and sorts with `Prefix`; when that choice would decide an
order against an `Exact` or `Prefix` candidate, the code stops at an open question.

**Order.** Learned entries for this query first (at least the declared count of successful opens with this
exact folded query, more first, then more recent); then tier; then fewer non-common readings (REQ-47, R-09);
then fewer jumps and earlier start; then more successful opens in total; then shorter name, folded name, key.
The key is total, so the same input, catalog and history give the same order (R-03). When two candidates are
told apart only by a non-common reading count and a deciding unit has several readings and no word entry, the
code stops at an open question. The check is exact: a character whose common reading is unknown widens a
candidate's reading count to a range, and the stop fires only when some choice of common readings would put
the two candidates in a different order than another choice would.

**Stops always run.** There is no switch that turns the checks for open questions off, in any build. The
shipped configuration and the tested one are the same.

**Learning.** Only a successful open is recorded (REQ-57). Clearing history empties recents and all counts
(REQ-58).

**Search runs synchronously on the UI thread** over the current snapshot. Each text change computes and
replaces the results before the next message is read, so stale results are never shown (REQ-53, PERF-08).

**The unresolved state.** The session makes exactly one search call per input, inside `catch_unwind` (safe
code). When the search reaches the marker of an open question, that input ends in an explicit unresolved
state: no result rows, the previous input's rows are not kept, and the view says that this input depends on an
open question in the specification. The next input searches normally. Any other panic is passed on. A
contained stop costs about 2 to 5 microseconds in a release build (measured by
`crates/ft-launcher-core/examples/unresolved.rs`); the search that reaches it ends early, so an unresolved input
is never slower than a resolved one.

How often input ends unresolved, measured with the same example after the start rule was answered (release
build). On CAT-A, the only prefix of a vector query that does is `bj`, on the way to L-02 and L-06 (the alias
编辑器 against 报告 2026.txt, whose 告 has several readings): the question of the common reading inside an unlisted
word. On the 2,000-entry benchmark catalog, over every one-, two- and three-letter query from `a` to `z`:

| Query length | Unresolved | Share | Search p50 / p95 |
| --- | --- | --- | --- |
| 1 letter | 18 of 26 | 69.2 % | 0.54 / 0.87 ms |
| 2 letters | 283 of 676 | 41.9 % | 0.69 / 1.20 ms |
| 3 letters | 462 of 17,576 | 2.6 % | 0.92 / 1.82 ms |

All of them come from the common-reading question.

## 4. Session

`Session` in core takes events (hotkey, second instance, text changed, keys, clicks, menu choice, deactivated,
dragged, catalog ready, launch finished, settings changed, monitors changed, commands) and returns effects
(show, hide, set text, move, launch, show menu, notify, redraw, save, register hotkey). Time enters as
milliseconds inside events; nothing in core reads a clock or a file.

The highlighted row is an index into the visible rows, kept valid by the session on every change: on any
result change it becomes the first row (REQ-67, K-05), and arrow keys wrap in the single column (REQ-68). The
view scrolls so the highlighted row, and the section header right above it, stay visible (REQ-69).

Input retention (REQ-08) compares the time since the last hide with the setting: up to the limit keeps the
text, beyond it clears it. A drag stores where the window was dropped, clamped into the work area of the
monitor it is on, in every mode; the remember-position mode uses the last drop. Before any drop, that mode
stops at an open question.

Launch outcomes carry the query that was typed, so learning records the right pair. Opening from the pinned or
recent area records the open but teaches no query. A launch that fails emits a notice and records nothing
(REQ-74); the Windows side shows it. A declined elevation prompt records nothing and shows nothing (REQ-75).
"Open location" is not an open of the entry and records nothing.

**Rule of the Windows crate: no borrow across a re-entrant call.** The Windows side applies effects without
holding any borrow of the session or the app state across a call that can re-enter the window procedure:
`ShowWindow`, `SetForegroundWindow`, `SetFocus`, `UpdateWindow`, `SetWindowPos`, `DestroyWindow`,
`TrackPopupMenu`, `SendMessage` and anything else that sends messages synchronously. It copies what it needs out
of the state, releases the borrow, then calls. Holding a borrow across such a call panics; the first spike run
hit exactly this.

## 5. Windows side

**Threads.**

| Thread | Owns | Talks by |
| --- | --- | --- |
| UI (STA) | window, input box, hotkey, render target, `Session` | window messages; search runs here |
| Indexer (STA, message-only window) | `CatalogBuilder`, directory watches, package listeners, retry backoff | posts a new snapshot to the UI thread |
| Scan workers (STA, short-lived) | one source scan | return the outcome over a channel; abandoned on a deadline |
| Launch (STA) | nothing lasting | posts the launch outcome |
| Icon (STA) | icon pixel cache | posts pixels to the UI thread |
| Writer | nothing lasting | writes a temp file, then an atomic replace |

Stops inside the search are contained by the session (section 3). For everything else, the window procedure
and every thread entry catch a panic, log it, and keep the process alive; a stop at any other open question
therefore costs that one action, not the process. Every profile keeps the default unwinding panic strategy.

**Window and input.** One top-level popup with the tool-window and topmost styles, created hidden at start and
reused, so it has no taskbar button and no Alt+Tab entry (REQ-09). The input box is the system edit control,
so caret, selection, clipboard and every input method behave as in any edit box. Enter and Esc are taken
from the message loop before translation; during input-method composition the system delivers them as the
process key, so they reach the input method, not the launcher (REQ-54).

**Summon.** On the hotkey message: remember the foreground window, read the pointer and its monitor, place,
show, take the foreground, focus the input, paint synchronously. Toggle and Esc on empty input give the
foreground back to the remembered window and hide (REQ-02, REQ-04). Deactivation hides (REQ-03).

**Launch.** On Enter the window hides first, after allowing any process to take the foreground, and the launch
thread then calls the shell. Shortcuts are handed to the shell as the shortcut file, so its own arguments and
start directory apply (REQ-73); an executable path gets its own folder as start directory. Packaged apps start
through the application activation manager. "Open location" opens the parent folder with the target
selected. Spike 1 compared this order with keeping the window cloaked until the shell call returns; both bring
the launched window to the front every time, and hide-first is kept (section 8).

**Drawing.** Direct2D with a software render target and DirectWrite, colour fonts on. Layout and hit testing
come from one core function, so what is drawn and what is clickable agree. Single column. Width 640 DIP or
the work-area width when smaller (WIN-06); height follows content up to the rows that fit. The render target
is kept while hidden: releasing it gave back no measurable private memory (section 8).

**Sources.** Start-menu folders of the current user and all users, recursively; the user and public desktop,
top level only. Shortcut target, arguments and start directory through the shell link object; display name
through the shell item, which applies localized names (REQ-23). Internet shortcuts: `http` and `https` links
are dropped, app-protocol links are kept when the scheme has a registered handler (REQ-21). Packaged apps:
the shell applications folder, an item counting as packaged when its `System.AppUserModel.PackageFamilyName`
property is present (resolved by name at run time, since the `windows` crate has no constant for it).

**Refresh (REQ-26, PERF-05).** No periodic timer while hidden. Directory change notifications per shortcut
folder; for packaged apps, both the package catalog events and a shell change notification on the
applications folder are registered (both register without error; neither has been seen to fire on a real
change on this machine). Any signal starts a 750 ms quiet period, then a rescan of that source only. On every
summon, a source last scanned longer ago than the declared bound is rescanned; for packaged apps that rescan
is what carries the bound until a signal is proven. A failed source retries at 5, 10 and 20 seconds and then
every 60 seconds, only while it is failed. No catalog cache on disk: the first snapshot is published as soon as
the first source finishes, and the empty view says entries are still loading until every source has been
scanned once (REQ-28).

**Elevation.** "Run as administrator" is offered for an entry whose launch target is an `.exe` file: a
shortcut to one, or a user-added one. Not for packaged apps, protocol entries, documents or folders. Other
script and command extensions stop at an open question in the menu builder, which the packaged-app menu
(O-09) never reaches.

**Do-not-disturb (WIN-10).** The module asks a `SummonGate` before summoning; it allows by default, and
04-preferences supplies the setting.

## 6. Tests

- **Core.** One test per vector id whose expectation the core can decide, named by the id, in
  `tests/vectors.rs`. It reads `specs/01-launcher.md` with `include_str!` and parses the CAT-A block, the M and H
  tables and LAYOUT-1, failing if it finds fewer rows than the spec has. Every query is typed into the session
  one character at a time, and after every character the view must be results for exactly that text or the
  unresolved state. One test runs every vector in a row. `tests/prefixes.rs` takes every prefix of every M, H, R
  and L query at two levels: the search over a set holding only the must-contain entry finds it and reaches no
  stop; and the session, typed key by key, is never left with rows of an earlier text and meets the vector at the
  full query. `tests/markers.rs` reaches each stop in the function that holds it with a should-panic test, and
  checks that search stops end in the unresolved state.
- **Headless Windows.** Real folder scans over temporary trees, shortcut files created at test time, launches of
  a probe example, storage.
- **Desktop.** Real window with injected input. Always a temporary data folder, injected source folders, an
  unusual hotkey, and the foreground window and pointer put back. The probe that stands in for a text editor
  has no input method attached; the launcher under test takes a test-only switch that detaches the input method
  from its input box for the tests that type letters, and S-11 runs without it. The input method active on the
  development machine turns injected letters into composition otherwise. The switch exists only under a cargo
  feature that the release binary does not enable, and the phase 4 measurements are taken on a build without
  it. Typing tests assert the final query; intermediate keys may show the unresolved state.
- **Needs a person.** The consent prompt (O-06, O-07), unplugging a monitor (D-07), changing scale (D-09),
  moving the taskbar (D-10), installing a packaged app (U-03, which also needs developer mode). Each is scripted
  up to the human step and asserts afterwards; its decision logic is covered by core tests. D-11 needs two
  monitors with different scale; this machine has one, so it is reported as not run.

## 7. Declared values

Declared before any measurement. A change needs a measurement that forces it.

| Item | Value |
| --- | --- |
| Default hotkey | `Alt+Space` |
| Learning count for R-04 | 2 successful opens of the same entry with the same folded query |
| PERF-05 refresh bound | 10 seconds for every source |
| PERF-06 ceiling | average at most 0.1 % of one logical processor |
| PERF-06 window | 600 seconds with the window hidden and no input, starting 60 seconds after the last hide |
| PERF-06 metric | process kernel plus user time from `GetProcessTimes`, divided by wall time |
| PERF-07 metric | `PrivateUsage` from `GetProcessMemoryInfo` is the pass or fail figure; working set is reported beside it |
| Window width W | 640 DIP |
| Input retention default | 30 seconds |
| Pinned and recent display limits | 10 and 10 |
| Layout | single column, so K-07 to K-10 do not apply |
| P-10 | A08 reappears in the recent area after it is unpinned |

## 8. Spike results

Machine: Intel Core i7-12700K (20 logical processors), 31.8 GB, NVIDIA GeForce RTX 5070 Ti and Intel UHD 770,
Windows 11 Pro 10.0.26200, one monitor 2560 x 1440 at 150 % (work area 2560 x 1368), en-US display language,
Chinese (Simplified) input method active. Release builds. The spikes are
`crates/ft-launcher-win/examples/spike.rs` (driver) and `spike_gui.rs` (probe and launcher windows); hotkey
Ctrl+Alt+Shift+F9.

**Spike 1: summon, focus, launch hand-off.** 20 runs per launch order. A probe window stands in for the text
editor and is clicked to the front before each run.

| Check | Hide, then launch | Cloak until the shell returns |
| --- | --- | --- |
| Launcher in front after the hotkey | 20/20 | 20/20 |
| `abc` typed 0 to 50 ms after the chord is released: all in the launcher, none in the editor | 20/20 | 20/20 |
| Hotkey again: window hidden and the editor has the focus back | 20/20 | 20/20 |
| Launched probe window in front within 3 s of Enter | 20/20, p50 30 ms, p95 35 ms | 20/20, p50 27 ms, p95 33 ms |
| Packaged Calculator in front after Enter | 3/3, max 99 ms | 3/3, max 83 ms |
| Enter to window gone | 4.3 to 5.0 ms | 0.15 to 0.19 ms |
| Shell call duration (probe executable / Calculator) | p50 12 ms / about 270 ms | p50 11 ms / about 265 ms |
| Hotkey handler (place, show, foreground, focus) | p50 10.5 ms, p95 14.4 ms | p50 9.6 ms, p95 13.8 ms |
| Chord sent in one burst with `abc` right behind it | 0/20 | 0/20 |

The last row is the limit of REQ-01: characters that reach the system before the launcher has handled the
hotkey go to the old foreground window, and the system then refuses the launcher the foreground because the
old window received the last input. Characters typed after the hotkey is handled (spike 2: about 9 ms after
the key-down) are never lost. Calculator launched from a background console process (not the foreground)
does not come to the front; launched from the foreground launcher it does.

Decision: hide first, as the base design says. Cloaking is faster to make the window disappear, but for the
length of the shell call (about 270 ms for a packaged app) an invisible window keeps the keyboard focus and
would take keys meant for the launched app.

**Spike 2: memory and summon time.** Launcher with the software render target after a full real scan (354
entries from all shortcut folders and the applications folder, 256 icons extracted at 32 px) plus the 2,000
benchmark names with their readings. 40 summons with the render target kept, 40 with it rebuilt each time.

| Measure | Software target | Hardware target (20 + 20 runs) |
| --- | --- | --- |
| Hidden, never shown: private / working set | 12.1 / 47.8 MB | 11.3 / 37.6 MB |
| Shown, 8 rows with icons: private / working set | 19.6 to 22.1 / 63.7 to 66.3 MB | 64.7 to 67.5 / 74.0 to 74.3 MB |
| Hidden after showing, target released: private | 19.8 MB | 67.3 MB |
| Hotkey key-down to focused input, p50 / p95 | 9.0 / 10.4 ms | 7.8 / 9.0 ms |
| Hotkey key-down to typed character shown, p50 / p95 | 17.0 / 20.4 ms (warm), 17.5 / 18.5 ms (rebuilt) | 16.0 / 21.3 ms |
| Paint of 8 rows, p95 | 2.1 ms | 2.1 ms |

The software target is kept: it meets PERF-01 with a wide margin and stays under both memory limits, while the
hardware target loads the graphics driver into the process and is over the 30 MB hidden limit. Releasing the
render target while hidden did not lower private memory, so the design keeps it and needs no timer for it.

**Spike 3: packaged apps.** The applications folder lists 175 items, 49 with a package family name; every
item whose id has the form `family!app` is among them. Calculator is found by its application id
`Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`, shown as "Calculator" (this machine's display language), with
a real icon (768 opaque pixels, 355 colours at 32 px). A full enumeration with names, ids and the package flag
takes 372 ms the first time and 207 ms p50 (214 ms max) after that. The package catalog opens for the current
user and all four of its events register; the shell change notification on the applications folder
registers. Neither was tested against a real package change: developer mode is off, and installing or
re-registering a package would change the operator's installed apps. The summon-time rescan of a stale source
(about 0.2 s, off the UI thread) carries PERF-05 for packaged apps until a signal is proven.
