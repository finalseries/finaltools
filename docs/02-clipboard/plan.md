# 02-clipboard: implementation plan

A plan for `specs/02-clipboard.md` (final 1). It names requirements and vectors by the spec's ids; "01" means
`specs/01-launcher.md`. Inputs: `specs/`, this repository, the crates in `Cargo.lock`, and reference documentation of
the Windows API and of those crates. No implementation code exists yet. Every number is labelled **measured** (with
where), **computed** (from stated sizes) or **guess** (to be replaced by a spike, section 1.8).

The design in one paragraph: the history lives on disk; while the windows are hidden the process keeps only a small
index of it (about 0.7 MB at the benchmark size). A clipboard thread reads and writes the system clipboard, an engine
thread owns the index and the files, and the existing launcher window gains a second mode, so the history window and
the input window are one top-level window that is never in both modes. Search reuses the launcher's matcher unchanged
through a shared crate. No new third-party crate is needed.

## 1. Architecture and memory strategy

### 1.1 Crates and modules

The workspace grows from two library crates to six. Pure crates carry `#![forbid(unsafe_code)]` and build on any OS.

| Crate | Kind | Holds |
| --- | --- | --- |
| `crates/ft-common` (new) | pure | Moved out of `ft-launcher-core` without change: `text.rs`, `reading.rs`, `name.rs`, `matcher.rs`, `pathkey.rs`, `placement.rs`, and the types `Hotkey`, `SummonPosition`, `SummonGate`. New: `SurfaceSpec` (a window's logical size, so `place` no longer reads the launcher's constants) and `surface.rs` (1.6) |
| `crates/ft-launcher-core` | pure | Unchanged behaviour. Re-exports the moved modules under their old paths (`ft_launcher_core::matcher` and so on), so launcher code and its tests compile untouched. Keeps what is the launcher's alone: `search.rs` (ranking), `user.rs` (learning), `catalog.rs`, `session.rs` |
| `crates/ft-clip-core` (new) | pure | History model, capture pipeline, dedupe, limits, expiry, take rules, settings, readouts, record codec of the store, bitmap (DIB) reader and writer as byte work, hash and checksum, search, the history-window session, layout |
| `crates/ft-win-common` (new) | Windows | Moved out of `ft-launcher-win`: `util.rs` (log, `guarded`, `Apartment`) and the atomic-replace and set-aside file helpers of `storage.rs`. Re-exported by `ft-launcher-win` under the old paths |
| `crates/ft-clip-win` (new) | Windows | Clipboard thread (listen, read, write), engine thread (drives the pure history, owns the files), source-application lookup, existence checks, search and preview workers, paste injection, scene building for the history mode |
| `crates/ft-launcher-win` | Windows | Still owns the window, the message loop, hotkeys, the renderer, monitors, theme, single instance, memory probe. `app.rs` gains the history mode and depends on `ft-clip-win` |

**Search without ranking (REQ-265, REQ-266).** `ft-clip-core` depends on `ft-common` only, so it can reach
`Query::parse`, `IndexedName` and `Matcher::match_name` and cannot reach `search.rs` (tiers as an order, REQ-55,
REQ-86 placement) or `user.rs` (learning, REQ-56 to REQ-58): the crate graph enforces what REQ-265 leaves out. A
history item is a hit when `match_name(q, name).is_some()` for one of its search names (REQ-267). Of the returned
`Match` only `highlights` is used (REQ-270); `tier`, `alt`, `jumps` are ignored. Hits keep the REQ-227 order: the
result is a filter over the zone order, never a sort. `Query::parse` returning `None` is the empty query (REQ-265).
Because the matcher is the same code, an amendment of 01's section 2.5 reaches both modules in one change.

### 1.2 Data shapes

Sketches of shapes, not code. Field types say what is kept, not how it is spelled.

| Shape | Content | Requirement |
| --- | --- | --- |
| `ItemId` | `u64`, never reused, assigned by the engine | — |
| `Entry` | `id`, `kind`, `zone`, `order: u64`, `last_used: i64` (wall clock, ms, for display and expiry), `source: SourceId`, `hash: u64`, `body: BodyRef`, `size` (text: UTF-16 units, UTF-8 bytes, code points; image: width, height; files: path count, files, folders, unknown), `summary` (text: at most 96 UTF-16 units from the first character that is not white space; files: first name; image: none) | REQ-202, REQ-259 to REQ-263 |
| `Kind` | `Text`, `Image`, `Files` | REQ-216 to REQ-218 |
| `order` | A logical counter raised on every copy, take, pin and unpin. The zone order is by `order` alone, so clock changes cannot reorder (REQ-227) | REQ-227 |
| Zones | `pinned: Vec<ItemId>` in pin order, first pinned first; `normal: Vec<ItemId>` by `order`, most recent first. The list shown is `pinned` then `normal`, each filtered by "not expired at this instant", then by type filter and query | REQ-227, REQ-234 |
| `BodyRef` | `InlineText { offset, len }` (text up to 8 KiB, in the log), `Blob` (larger text, image pixels), `InlinePaths` (file list, in the log) | 1.3 |
| `TextBody` | UTF-16 code units exactly as read up to the terminator, so unpaired surrogates survive (REQ-220, REQ-238). No `Debug`, no `Display`, no `Serialize` | REQ-220 |
| `ImageBody` | width, height, 32-bit BGRA rows top-down, uncompressed. Metered size = width × height × 4 | REQ-221, REQ-240 |
| `FilesBody` | paths in copy order, each with `File`, `Folder` or `Unknown` | REQ-216 |
| `SourceId` | index into an interned table of application display names; index 0 is 未知来源 | REQ-202 |
| `ClipSettings` | `record: bool` (on), `hotkey: Hotkey` (`Alt+Shift+V`), `max_items` (2,000; 1 to 10,000), `retention_days` (90; 1 to 3,650), `text_limit_bytes` (1,048,576; 1 to 4 MB), `image_limit_bytes` (64 MB; 1 byte to 256 MB), `image_total_bytes` (1,024 MB; 1 byte to 8,192 MB), `file_list_limit` (100; 1 to 1,000), `default_take` (`Paste`). All byte limits are stored in bytes, so every value of chapter 4 can be set. Stored in `clipboard.json` in the data folder, watched and applied without a restart like the launcher's settings; also reachable in process for 04 | REQ-297 |
| `Readouts` | `total`, `text`, `image`, `files`, `pinned`, `image_metered_bytes`, `disk_bytes` (sum of the lengths of the log and blob files, kept as a running total). Counts cover every item not expired at the instant of the call, whatever the window's filter | REQ-298 |

**Identity and deduplication keys (REQ-223).** The key finds candidates; equality is always confirmed on content.

| Kind | Key (`hash`) | Confirmation | Notes |
| --- | --- | --- | --- |
| Text | 64-bit hash of the UTF-16 units | unit-by-unit compare with the stored body | no folding of any kind (CD-03, CD-04) |
| Image | 64-bit hash of width, height and the BGRA rows | streamed compare with the stored pixel blob | a blob that is missing or fails its checksum cannot confirm, so an invalid item never dedupes (REQ-230, CI-03) |
| Files | 64-bit hash of the sorted set of `PathKey`s | set compare of `PathKey`s; two spellings that differ only in letter case and both exist are checked against the file system (same volume and file index) before they count as one | order not counted (CD-09); kind change keeps the item (CD-12) |

The hash is written in this repository (a word-wise multiply-and-rotate function with pinned test values); it is not
`std`'s hasher, whose output may change between toolchains. Collisions are harmless because of the confirmation.

**The capture decision** is one pipeline in the REQ-214 order. Stages 0 to 3 run on the clipboard thread while or
right after the clipboard is open; stages 4 and 5 on the engine thread. Each stage is a pure function in
`ft-clip-core` over data its adapter hands in.

| Stage | Input | Rule | Outcome when it stops |
| --- | --- | --- | --- |
| 0 recording | setting | off: the clipboard is not opened at all | `Off` (REQ-208) |
| 1 sensitive | names of the formats present; the bytes of `CanIncludeInClipboardHistory` only | present `ExcludeClipboardContentFromMonitorProcessing` or `Clipboard Viewer Ignore`; or `CanIncludeInClipboardHistory` that is not exactly a 4-byte 0 or 1, or is 0 | `Sensitive`: carries no content, no source, no size (REQ-210, REQ-211). `CanUploadToCloudClipboard` is not looked at (REQ-212) |
| 2 classify | formats present, text emptiness | file list with at least one path → Files; else non-blank text → Text; else bitmap → Image | `Unsupported` or `Blank` (REQ-215, REQ-219, REQ-206) |
| 3 single limits | text UTF-8 size counted without copying, bitmap header, path count | over `text_limit_bytes`, `image_limit_bytes`, `file_list_limit` | `TooLarge` (REQ-239, REQ-240, REQ-242); the content is never copied out |
| 4 dedupe | `RawCopy`, index | same as a normal-zone item: refresh time, source, move to front, files take the new order and kinds; same as a pinned item: refresh, position kept | `Refreshed` (REQ-225, REQ-226) |
| 5 admit | `RawCopy`, index, limits | a new image whose metered size plus the pinned images' sum exceeds the image total: stop. Else persist, add at the front, then evict normal-zone images from the back until the image sum fits, then normal-zone items from the back until the count fits | `ImageQuota`, `StoreFailed` (REQ-246), or `Added { evicted }` (REQ-241, REQ-232, CG-18) |

`Decision = Off | Sensitive | Unsupported | Blank | TooLarge | Refreshed | ImageQuota | StoreFailed | Added`. Only
`Refreshed` and `Added` change the history.

**The take outcome (2.10).**

| Step | Shape | Meaning |
| --- | --- | --- |
| request | `Take { id, mode: Paste or CopyOnly }` | from Enter, double click, menu or key |
| engine check | `Refused(ImageUnavailable or AllPathsGone or Gone)` | nothing written, window stays, notice, item untouched (REQ-243, REQ-245, REQ-286) |
| write | `Busy` after the 500 ms write deadline | nothing written, no paste, window stays, notice, item untouched (REQ-286, CP-14) |
| write | `Written { skipped_paths }` | the item is refreshed as REQ-229 says; the window hides; a notice when paths were skipped (REQ-245) |
| after `Written`, mode `Paste` | `Sent` or `NoOrigin` | `Sent`: the origin window has the foreground and got one paste chord. `NoOrigin`: no input is sent, notice 已复制，请手动粘贴 (REQ-282). A paste the origin ignores is `Sent` and is not detected (REQ-283) |

REQ-286 lists the unsuccessful takes; `Written` followed by `NoOrigin` is not among them, so it refreshes the item.

### 1.3 On-disk layout

Everything is under `<data folder>\clipboard\`; the settings file `clipboard.json` sits beside the launcher's files.
The data folder is the launcher's (`%LOCALAPPDATA%\FinalTools\launcher`, or `--data-dir`), per user, local (REQ-299).

| File | Content | Written |
| --- | --- | --- |
| `history.log` | Records: sync mark, kind, length, checksum, payload. `Add` (all metadata; small text and file paths inline), `Touch` (id, order, time, source), `Pin`, `Unpin`, `Source` (interned name), `State` (remembered window position) | appended by the engine thread, one record per change |
| `blobs\<id>.txt` | text above 8 KiB, UTF-16LE | temp file, then rename |
| `blobs\<id>.px` | header (id, width, height, pixel checksum) and raw BGRA rows | temp file, then rename |
| `blobs\<id>.th` | thumbnail, at most 256 px on the long side, aspect kept, raw BGRA | temp file, then rename; rebuilt from `.px` when missing |

| Event | What happens |
| --- | --- |
| Order of a capture | blob files first, then the `Add` record, then the index changes and the UI is told. The history changes only after the append succeeded |
| Crash mid-write | A torn record fails its length or checksum. The loader skips it and resynchronises on the next sync mark, so later records load (REQ-247). A blob with no `Add` record is an orphan and is deleted by the start-up sweep. An `Add` whose blob is missing is an invalid image (REQ-243) or, for large text, a record that is dropped |
| Full disk, unwritable folder (REQ-246) | The blob write or the append fails; a partial append is cut back to the old length; the outcome is `StoreFailed`; clipboard and history are untouched. The user learns of it from a status line in the history window and, for the first failure of a streak only, the non-focus notice window; never a dialog per copy |
| Partly unreadable store (REQ-247) | Each record stands alone. Unreadable records are skipped and counted in the log (counts only); the file is kept, the program starts and captures. A file that cannot be opened at all is set aside by the first successful write, as the launcher does |
| Missing or damaged pixel blob (REQ-243) | Validity = file present, expected length, header matches, pixel checksum matches. Checked for the rows on screen in the background after a summon, for the highlighted item when its preview is decoded, and before every take. An invalid item shows 图片不可用 in row and preview, refuses takes, can be deleted, still counts in the image sum and obeys capacity and expiry |
| Delete one item (REQ-290) | Disk first, then the index: the `Add` record's payload is overwritten in place with zeros and its header rewritten as dead, the blob files are deleted. Declared time: 2 seconds while running; a delete interrupted by a crash is finished by the start-up sweep before the window can be shown |
| Clear (REQ-294) | The same per item. Declared time: 10 seconds |
| Eviction and expiry | The same per item; expired content is deleted within 60 seconds of the instant it expires while the program runs (a one-shot timer for the earliest expiry, re-armed on change and on a clock change; no periodic timer), otherwise at the next start. Subject to the fourth gap of section 3 |
| Compaction | When dead and superseded records exceed half of the log (and at start when above a quarter), the engine writes a new log and renames it over the old one. Deleted content is already zeroed, so compaction carries no deadline |

**Sensitive content never reaches disk or logs (REQ-210, REQ-211).** Four layers:

1. Order: the clipboard thread reads the format names first and stops at stage 1. Nothing but names and the 4 bytes
   of `CanIncludeInClipboardHistory` has been read; no source lookup is made; the engine thread is not told.
2. Construction: `RawCopy` has one constructor, reachable only after stage 1 returned "admit". The engine, the store,
   the UI and the in-process interface for other modules (03's carry-in) see `RawCopy` or items made from it, nothing
   else.
3. Logging: content types have no `Debug` or `Display`. The clip crates log through a closed set of events (ids,
   kinds, sizes, durations, error codes); a path or a text can therefore not be formatted into a log line or a panic
   message (REQ-299).
4. Proof: CS-01, CS-07 and CS-09 scan every file in the data folder, the log included, for the text in UTF-8 and
   UTF-16 and for a window of the image's pixels.

### 1.4 Clipboard listening and writing

**Threads.** UI (existing): window, hotkeys, both sessions. `clip-io` (new, permanent): a message-only window; the
only thread that opens the clipboard. `clip-engine` (new, permanent): owns the index and the files. `clip-search`
and `clip-preview` (new, alive only while the history mode is shown). A read that waits on a slow source application
therefore never blocks the hotkey.

| Topic | Design |
| --- | --- |
| Event driven (REQ-201, PERF-206) | `AddClipboardFormatListener` on the message-only window; work starts only on `WM_CLIPBOARDUPDATE`. No polling and no timer while idle |
| Telling writes apart (REQ-209, REQ-285, 1.3 of the spec) | By the clipboard sequence number. After each own write the thread records the number (`ignored`); an update whose number equals an ignored one or the last one handled is dropped. A take is an ignored write. A write another FinalTools module makes at the user's request goes through `copy_for_user` and is captured, with the source FinalTools (also recognised by the clipboard owner's process). A temporary borrow goes through `borrow`, whose writes, restore included, are ignored and change no order. No marker format is put on the clipboard, so a take looks like any copy (WIN-208) |
| Start, switch off and on (REQ-205, REQ-208) | At start and when recording is switched on, the last handled number is set to the current one: what is already there is not captured (CR-02, CR-04) |
| Delete and clear (REQ-291, REQ-295) | They do not touch the clipboard and produce no update, so nothing is captured again (CT-06) |
| Contention on read (REQ-204) | `OpenClipboard` is retried on a timer message at 0, 5, 10, 20, 40, 80, 160, 320 ms and then every 100 ms up to the declared 800 ms. A number that changes meanwhile restarts the read for the new content with a new deadline. Past the deadline the copy is given up silently (CR-07) |
| Contention on write (REQ-286) | The same schedule up to the declared 500 ms; the window stays shown while waiting; `Busy` after it |
| Not holding the clipboard (PERF-209) | While open: list formats, stage 1 to 3, lock and copy the bytes out, close. No file access, no hashing, no decoding, no call into another thread while open. An oversized content is refused from its header or a bounded scan and never copied. A write prepares all bytes before opening |
| 20 copies at 0.1 s (PERF-207, REQ-203) | The read is the only step tied to the clipboard and takes microseconds for short text; the result is queued to the engine in arrival order with its sequence number. Engine work (hash, append) cannot delay the next read. A change of number without a queued update at a summon triggers one catch-up read |
| Lock, sleep, remote desktop (WIN-209) | The window registers for session notifications and handles power resume. On unlock, reconnect, switch back and resume the listener is removed and added again and the sequence number compared; a difference runs the normal pipeline once. Being keyed by number, this cannot capture twice |
| Formats read | Files: the file-drop format. Text: Unicode text up to its terminator (the system supplies it from other text formats). Image: the device-independent bitmap formats, decoded by the pure reader for uncompressed and bit-field layouts; any other layout through the bitmap handle and `GetDIBits`. Registered picture formats: first gap of section 3 |
| Formats written (REQ-281) | Text: Unicode text only (CK-02). Image: the standard bitmap formats; which ones, and the alpha rule, wait on gaps 2 and 3. Files: the file-drop format of the paths that exist plus the preferred drop effect "copy" (CP-11) |
| Source application (REQ-202) | Foreground window at the time the update is handled → process → the file description of its executable, else the file name; 未知来源 when it cannot be read. Display is the name only (no icon), which keeps icons out of the memory budget |

### 1.5 Search in bounded memory and time

A full `IndexedName` costs 88 bytes plus 56 per character (01 design, section 3). For 1,600 texts of 2,000 characters
that is 179 MB (computed), so the launcher's "index every name once" cannot be used. The plan keeps the matcher as
the only definition of a hit and bounds the work around it.

- **Reference path.** `hit_ref(q, item)`: build `IndexedName::new` for each search name of REQ-267, call
  `match_name`. Every CQ vector is tested against this path.
- **Fast path**, required to give the same answer as the reference path for every input:
  1. *Literal.* Per search name, the folded text without white space (`flat`, the same function `IndexedName::new`
     uses, exposed by `ft-common`). `flat.contains(q.key)` is the literal form of REQ-42 and REQ-48 exactly as
     `matcher::literal` tests it. Built on the search worker when the history mode is shown, dropped at hide.
  2. *From the start.* The other forms start at the first character of N (REQ-82), and each character of Q uses up
     at least one unit of N (REQ-43 to REQ-46). The worker builds `IndexedName` for a head of the name: its shortest
     prefix holding 24 word starts or Han characters, at most 64 characters. When the head holds more such starts
     than Q has characters, the forms other than the literal one give the same answer on the head as on the name,
     so `match_name(q, head)` is used. Otherwise, or when the
     name is no longer than its head, the reference path decides.
  3. A first-unit filter skips step 2 for names whose first character cannot begin Q.
- **Differential test.** A core test runs both paths over generated names and queries (all character classes, long
  runs, every query of the CQ tables and of 01's M, H, X and Y tables, every prefix of each) and fails on any
  difference. It is the guard when 01's rules are amended.
- **Marks (REQ-270).** For the rows on screen the worker returns the characters to mark: the first literal occurrence
  when the literal form hits, else the `highlights` of the match from the start. The summary shows the fragment
  around the first mark when it lies outside the REQ-260 range; a file item shows the first name that hits.
- **Staleness (REQ-272).** Each request carries a generation; the UI applies only the newest (01's REQ-53).
- **Bounds.** `flat` cache at most 16 MB, most recent items first; a text beyond it is folded from disk in 64 KiB
  pieces during each search. Head cache at most 8 MB. Worst case: many long names that begin with one unbroken run of
  lower-case letters send every non-literal query to the reference path; the UI stays live because search is off its
  thread (PERF-210).

### 1.6 The history window

One top-level window, two modes. The window, its edit control, its render target, the hotkey handling and the
remembered "previous window" already exist in `ft-launcher-win::app`; the history is a second mode of that surface.

| Topic | Design | Requirement |
| --- | --- | --- |
| Never both shown | `surface.rs` (pure, `ft-common`): state `Hidden`, `Launcher` or `History`, plus `origin`. A hotkey for the other mode is one step: the current session is told to hide without giving the focus back, the surface is re-laid out and moved, the other session is summoned. There is no instant with two windows because there is one window | REQ-255 |
| Origin window | Set when the surface leaves `Hidden`: the foreground window at that instant unless it belongs to FinalTools; kept across mode switches; cleared at hide. Both modes give the focus back to it | REQ-287, CP-15, CW-06 |
| Hotkey | A second `RegisterHotKey` id on the same window. Default `Alt+Shift+V`. A failure shows the launcher's notice (REQ-05). What a value equal to the launcher's hotkey does waits on the seventh gap | REQ-248, REQ-249 |
| Toggle, Esc, click elsewhere | The launcher's paths: toggle and Esc on empty text restore the origin; deactivation hides, except while the window's own menu or dialog is open | REQ-251 to REQ-253 |
| Each summon | Text empty, filter 全部, first row highlighted; nothing kept from the last time | REQ-250 |
| Placement | `place` with the history `SurfaceSpec`: 760 × 480 DIP (W = 760). The launcher's "summon position" setting is read; the remembered position is the history mode's own, stored in `history.log` | REQ-257, WIN-201, CM-01 to CM-03 |
| Small work areas | Narrower than 760 DIP: the preview pane is dropped and the list takes the width. Shorter than 480 DIP: fewer rows | WIN-203, CM-05 |
| Layout | Input row with four filter chips; list of 44 DIP rows (type mark, summary, source, time, pin mark, a rule between the zones) on the left; preview on the right; a status line | REQ-259 to REQ-263 |
| Keys | Enter: default take. Ctrl+Enter: paste. Shift+Enter: copy only. Ctrl+P: pin or unpin. Ctrl+D: delete. Tab and Shift+Tab: filter. Apps key or Shift+F10: item menu. Ctrl+M: window menu with the four clear commands. None is a single key that edits the search box | REQ-269, REQ-275 to REQ-278 |
| Paste | After `Written`: hide, give the foreground to the origin, confirm it is the foreground, then send V with Ctrl (Ctrl is not pressed again when it is physically down). Paste is bound only to Enter and Ctrl+Enter, so no other modifier can be down by design | REQ-280, REQ-284 |
| Clear | A small dialog owned by the window (the alias prompt's pattern) with a check box 同时移除置顶项, off by default | REQ-292, REQ-293 |
| Change while shown | The engine publishes the new zone lists; the session keeps the highlight on the same `ItemId`, else the next, else the previous | REQ-258, CW-10 |
| Preview | Text: only the lines in view are laid out. Image: the thumbnail at once, then a copy scaled on the preview worker to the pane's pixels, never above the original size. Scaled from the stored pixels to the monitor's pixels, so no system stretching | REQ-263, PERF-203, WIN-202 |
| Pin limit | 100 | REQ-236 |
| Do-not-disturb | The existing `SummonGate` is asked for this mode too | WIN-204 |

### 1.7 Memory budget

Metric: `PrivateUsage`, as 01 declared. 30 MB = 31,457,280 bytes.

**Hidden, benchmark size (2,000 items, 100 images of 1920 × 1080).**

| Structure | MB | Label |
| --- | --- | --- |
| Launcher hidden after its full measurement sequence | 22.6 | measured: 01 report, section 2, PERF-07 (`2e778e3`); 13.5 before the first summon, 23.1 on `63e6543` (section 2a) |
| Index, texts: 1,600 × (116-byte entry + up to 208 bytes of summary) | 0.52 | computed |
| Index, files: 300 × (116 + 96) | 0.06 | computed |
| Index, images: 100 × 116. No pixels, no thumbnail | 0.01 | computed |
| Maps by id and by hash, zone lists | 0.09 | computed |
| Source name table | 0.02 | guess |
| Two permanent threads, two more modules | 0.1 | computed from measured: 0.41 MB for 15 stacks, 1.27 MB for 87 modules (report 2a) |
| Residue of the history mode after use: glyph caches, the larger render target | 1.5 | guess (spike S2) |
| Text bodies, search text, heads, thumbnails, preview pixels, worker threads | 0 | by design: dropped at hide; pixel buffers come from `VirtualAlloc` and go back at `VirtualFree` |
| An image this program put on the clipboard | 0 or 8.3 | unproven (spike S1) |
| **Total** | **24.9** | margin 5.1 MB if S1 shows 0 |

**From 100 to 129 images.** Each image adds one entry, two map slots and one list slot: about 160 bytes (computed).
29 images add about 4.6 KB against the allowance of 8,294,400 bytes. Repeated runs of one build differ by up to
0.6 MB (measured, report 2a), which is far below the allowance, so the difference can be measured.

**Shown.**

| Structure | MB | Label |
| --- | --- | --- |
| Hidden total | 24.9 | above |
| Window shown: target, text layouts | 6.9 | measured for the launcher: 29.5 shown against 22.6 hidden (report, section 2) |
| Search text of 1,600 texts, at most 2,000 Han characters each, 3 bytes per character | 9.6 | computed, worst case |
| Head cache | 8.0 | cap |
| 32 thumbnails of at most 192 × 108 px, each also held by the renderer | 5.3 | computed |
| Preview image at the pane's size (880 × 800 px at 200 %), twice | 5.6 | computed |
| Text preview of a 1 MB text | 4.0 | guess (spike S6) |
| Two worker threads | 0.1 | computed |
| **Total** | **64.4** | against 80 MB; margin 15.6 MB |

Transient: capturing or taking an image holds one copy of its pixels (8.3 MB for the benchmark image, up to 64 MB at
the single-image limit) until the blob is written or the clipboard closed; PERF-208 allows it within PERF-205's time.

### 1.8 Unproven, and the smallest prototype for each

Throw-away programs, as 01's spikes were; results go into `docs/02-clipboard/design.md` before phase 2.

| Id | Unproven | Smallest prototype | If it fails |
| --- | --- | --- | --- |
| S1 | Whether pixels handed to `SetClipboardData` stay charged to this process afterwards | Put an 8.3 MB bitmap on the clipboard, read `PrivateUsage` before and 1 s after closing, 10 runs | Delayed rendering for images: render from the blob on request and when clipboard ownership ends |
| S2 | Hidden private bytes after the surface was used at history size | Resize the launcher's window to 760 × 480 DIP, draw 10 rows and a 1080p bitmap, hide, run the 01 memory steps | Shrink the target at hide; else release it at hide for this mode |
| S3 | Sequence numbers: one stable value after an own write; no second update from reading a delayed format; listener alive after lock, sleep and reconnect | A listener that logs number, owner and formats; 20 copies at 0.1 s with a second process holding the clipboard 50 ms at random; lock, sleep and reconnect by hand | A registered marker format on own writes (costs the WIN-208 argument); re-registration on every summon |
| S4 | Search cost: `IndexedName::new` per 2,000-character name; the fast path over the benchmark history per key | A bench in the style of `examples/bounds.rs` | Smaller heads, a larger literal share, a looser PERF-210 declaration |
| S5 | Focus back to the origin, then one paste, with Enter or Ctrl+Enter still down | 50 tries against the editor probe, as 01's spike 5 | Wait for the foreground change event before sending |
| S6 | Laying out a 1 MB text preview, one line of 1,048,576 characters included | A window that lays out the lines in view only; time and private bytes | A plain multi-line edit control for texts above a size |
| S7 | Pictures with alpha pasted into two real editors (after the first three gaps are answered) | By hand | Add or change the written formats as answered |

## 2. New dependencies

**No new crate and no version change.** `Cargo.lock` gains only the four new workspace members. The Windows calls
come from `windows` 0.101.0, already locked, with six more features on the crates that use them:

| Crate | Version | Licence | Change | Purpose | Brings in | Needed by |
| --- | --- | --- | --- | --- | --- | --- |
| `windows` | 0.101.0 (unchanged) | MIT OR Apache-2.0 | features `Win32_System_DataExchange`, `Win32_System_Memory`, `Win32_System_Ole`, `Win32_System_RemoteDesktop`, `Win32_System_Power`, `Win32_System_Time` | clipboard calls and listener; global memory; clipboard format ids; session notifications; resume; local time for the row's time | nothing: the features gate modules of the same crate | REQ-201, REQ-281, WIN-209, REQ-259 |
| `serde`, `serde_json` | 1.0.229, 1.0.154 (unchanged) | MIT OR Apache-2.0 | used by `ft-clip-core` too | `clipboard.json` | nothing new | REQ-297 |

Gate trial, run in this worktree: `cargo add -p ft-launcher-win windows@0.101 --features` with the six features, then
`cargo deny check licenses sources bans`. Result line: `bans ok, licenses ok, sources ok`. `Cargo.lock` did not
change (`git diff --stat` listed the one manifest only). The manifest was restored with `git checkout`; the clean
tree gives the same result line.

In place of each crate considered:

| Considered | In its place |
| --- | --- |
| A clipboard crate | The `windows` crate's clipboard functions directly, on one thread |
| An embedded database | The record log of 1.3, written in this repository |
| An image codec crate, or the system imaging component | Raw BGRA blobs and a pure bitmap reader and writer; nothing is compressed |
| A hash or checksum crate | A 64-bit hash and a 32-bit checksum written in `ft-clip-core`, with pinned test values; content equality is always confirmed |
| A memory-map crate | Plain reads; nothing is mapped |
| A date and time crate | `std::time` for stored instants, the system's local-time conversion for display |
| A Unicode segmentation or width crate | Not needed: REQ-263 counts code points, and `char::is_whitespace` is the White_Space property 01 already uses |

## 3. Spec gaps

Ten behaviours the plan needs and `specs/` does not determine. Ids are not assigned here; the owner decides first and
`specs/GAPS.md` is not edited by this plan. "Blocks" names the work that waits; everything else goes on.

| # | Ids | Undetermined | `Question:` | Blocks | Goes on without it |
| --- | --- | --- | --- | --- | --- |
| 1 | REQ-215, REQ-217; CK-04, CK-06 | "位图图片" is tied to the standard formats [P5]; a copy may carry a picture only in a registered format | Under REQ-215 and REQ-217, does content that carries a picture only in a registered clipboard format such as `PNG`, with no standard bitmap format, contain a bitmap picture? | the format list of stage 2 for images | text, files, standard bitmaps |
| 2 | REQ-281, REQ-221; CP-08, CP-09 | Which formats a taken image must be offered in; "常见程序" is not a list | Under REQ-281, in which clipboard formats must a taken image item be offered: the standard bitmap formats only, or others as well? | the image branch of the clipboard write | image capture, storage, preview |
| 3 | REQ-221, REQ-223; CD-11, CP-09 | A 32-bit bitmap whose header declares no alpha channel still has a fourth byte per pixel | Under REQ-221 and REQ-223, when a copied 32-bit bitmap's header declares no alpha channel, is the fourth byte of each pixel part of the picture (kept, compared and written back) or ignored? | the image hash, the pixel compare, the blob format | everything but images |
| 4 | REQ-233, REQ-234, REQ-237; CL-05, CL-09 | Expiry is judged at viewing time, while content is deleted in the background: after the deletion the item cannot come back, before it it can | Under REQ-233, REQ-234 and REQ-237, once an item has expired, does it stay removed when the system clock is set back or the retention is raised before its content was deleted? | when expired content may be deleted from disk | the view-time rule, all CL vectors |
| 5 | REQ-216; CK-17 | "未知" is defined for paths that no longer exist; a path may exist and yet not answer in time | Under REQ-216, which kind is recorded for a path whose kind cannot be read within the capture deadline, for example on an unreachable network share? | the deadline branch of the existence check | file capture for paths that answer |
| 6 | REQ-262, REQ-267 | The name is the last segment of the path; a drive root such as `D:\` has none | Under REQ-262 and REQ-267, what is the name of a path that has no last segment, such as a drive root? | summary and search name of such a path | every other path |
| 7 | REQ-249, REQ-297 | The two hotkeys must differ; nothing says what a change that makes them equal does | Under REQ-249, when a settings change would make the history hotkey equal to the launcher's hotkey, which of the two is refused and what does the user see? | validation of the two hotkey settings | hotkey registration and its failure notice |
| 8 | REQ-220, REQ-238, REQ-260, REQ-263, REQ-267 | Unpaired surrogates are kept and counted; how one is shown and whether a query can match it is not stated | Under REQ-260, REQ-263 and REQ-267, how is an unpaired surrogate code unit of a text item shown, and can a query match it? | display and search name of such text | storage, size, count and take of such text |
| 9 | REQ-216, REQ-242, REQ-223 | REQ-223 speaks of a set; a copied list may name one path twice | Under REQ-216 and REQ-242, when a copied file list names the same path more than once, is each occurrence recorded and counted toward the limit? | the path count of stage 3 for such lists | lists without repeats |
| 10 | REQ-223; CD-09 | Two spellings that differ only in case are one path when the system resolves them to one target; the system cannot be asked once a path is gone | Under REQ-223, are two path spellings that differ only in letter case the same path when neither can be resolved because the paths no longer exist? | that branch of the file compare | paths that exist |

Boundaries read as determined, with the clause that decides them: an oversized content never falls back to another
type and never refreshes an equal item (REQ-214, stages 3 before 4); a re-copied existing image is a refresh even in
the over-limit state, since REQ-241 belongs to stage 6 of REQ-214; a paste that ends in REQ-282 is a successful take
(REQ-286 lists the unsuccessful ones); `CanIncludeInClipboardHistory` that is not a 4-byte 0 or 1 excludes (REQ-211).

Implementation-defined choices made here, not gaps: the default hotkey, the keys of 1.6, the pin limit of 100, the
file-list default of 100, the setting ranges, the deadlines (read 800 ms, write 500 ms, delete 2 s, clear 10 s,
expiry 60 s), the window size, source shown by name, `disk_bytes` as the sum of file lengths.

## 4. Tests and acceptance

### 4.1 Vectors by layer

**C** core unit test, no operating system (`crates/ft-clip-core/tests/vectors.rs`, tables parsed from the spec text
with `include_str!`, one test per id, a count check against the spec). **H** headless Windows
(`crates/ft-clip-win/tests/`): the real clipboard through a test window, real files, the real engine and store, no
application window; feature-gated and serial, because the clipboard is the operator's. **D** desktop
(`tests/desktop.rs`): the real binary, injected input, the state file. **M** manual, steps in the report.

| Group | C | H | D | M |
| --- | --- | --- | --- | --- |
| CK-01 to CK-17 | 01 to 06, 08, 10 to 13, 15, 16 | 07, 09, 14, 17 | | |
| CS-01 to CS-10 | 03, 04, 08 | 01, 02, 05, 06, 07, 09, 10 | | |
| CD-01 to CD-12 | 01 to 08, 10, 11 | 09, 12 | | |
| CL-01 to CL-09 | all (time is an input) | | | |
| CG-01 to CG-18 | all | | | |
| CI-01 to CI-08 | | | all | |
| CQ-01 to CQ-31 | all | | | |
| CW-01 to CW-11 | 11 | | 01 to 10 | |
| CN-01 to CN-08 | 01 to 07 | | 08 | |
| CP-01 to CP-16 | | 08, 09, 13 | 01 to 04, 06, 07, 10, 11, 12, 14, 15, 16 | 05 |
| CT-01 to CT-11 | 01, 02, 04, 07 to 10 | 03, 05, 06, 11 | | |
| CR-01 to CR-07 | | 01 to 05, 07 | 06 | |
| CM-01 to CM-05 | 01, 02, 03, 05 | | | 04 |
| D-01 to D-11, history window | 01 to 06, 08 | | | 07, 09, 10, 11 |
| **Count (174)** | **110** | **26** | **32** | **6** |

Each vector has one proving layer. Many are also run a layer up as a smoke check: CG-01 and CG-05 on H with real
sizes; CD-07, CT-01 and CW-10 on D; D-01 and D-06 on D, as for the launcher.

Not reachable by an automated layer:

| Vector | Reason | Automated part |
| --- | --- | --- |
| CP-05 | the origin must run elevated, which needs the consent prompt | the paste path with an origin that ignores input (D) |
| CM-04, D-11 | two monitors with different scaling, and a judgement of sharpness | scaling arithmetic and re-layout on a DPI change (C) |
| D-07, D-09, D-10 | unplugging a monitor, changing scaling, moving the taskbar | the geometry on LAYOUT-1 (C) |

Also by hand, although their vectors are automated: what the file manager and a mail program really put on the
clipboard (CK-08, CK-12, CK-14 are fed by a test window), and two real image editors for CP-08 and CP-09 (H reads the
clipboard back and compares pixels). D-02 to D-05 and D-08 need more than one monitor on the desk; this machine has
one, so their desktop runs are reported as not run, as in 01.

Test means added, all behind the `desktop-tests` feature: the state file gains mode, filter, rows, marks, highlight,
preview descriptor, status line and readouts; a clock-offset file for expiry smoke tests; `ft-probe` gains modes to
copy text, a bitmap, a file list or any named format with given bytes, to hold the clipboard open for a time, and a
multi-line editor. The H and D kits save the operator's clipboard text before a test and put it back after.

### 4.2 Performance

Machine, build and method as the 01 report: release binary without test features, read from outside the process,
32 samples, nearest-rank p95. The benchmark history is made by a harness tool that calls the store's writer
(`ft-clip-win` as a library) into a temporary data folder: 1,600 texts (lengths spread from 1 to 2,000 characters, a
quarter at 2,000 Han characters), 300 file items of 1 to 5 paths in a temporary tree, 100 generated 1920 × 1080
pictures, all distinct, from a fixed seed. One H test checks that a store filled by real copies holds the same
records. Each row's baseline is measured first, on the same build, with an empty history.

| Id | Metric | Probe | Fails when |
| --- | --- | --- | --- |
| PERF-201 | hotkey key-down to the surface in front with the input focused, and to the first screen frame equal to the final one | as PERF-01 (launcher baseline: 12.64 and 46.52 ms p95, measured) | p95 of either > 100 ms |
| PERF-202 | one character, or one filter step, to the first frame equal to the settled one | as PERF-02, 36 characters and 4 filter steps | p95 > 100 ms |
| PERF-203 | arrow key to the preview frame | frame capture of the preview pane; text items and image items apart | text p95 > 100 ms; image first frame p95 > 100 ms or sharp frame p95 > 1 s |
| PERF-204 | Enter to the surface not visible; Enter to the text in the editor probe | `IsWindowVisible`; the probe's text; a text item of 2,000 characters | hide p95 > 100 ms, or text p95 > 1 s, or any sample without the text |
| PERF-205 | a copy by the probe to the row on screen, window shown | frame capture and the probe's timestamp | p95 > 1 s |
| PERF-206 | idle processor use, declared as in 01: at most 0.1 % of one logical processor over 600 s, from 60 s after the last hide, `GetProcessTimes` | the harness checks the clipboard sequence number did not move during the window (launcher baseline 0.0078 %, measured) | average > 0.1 % |
| PERF-207 | 20 distinct short texts 0.1 s apart, 32 rounds | the first 20 rows after each round | any round with a text missing or out of order |
| PERF-208 | `PrivateUsage`: hidden before the first summon, hidden after the whole sequence, shown maximum, at 100 images; then 29 more pictures copied through the real clipboard, hidden again after 2 s; and a fresh process on a 129-image store | `GetProcessMemoryInfo`; the memory probe for the breakdown | hidden > 30 MB at 100 or at 129; or hidden(129) − hidden(100) ≥ 8,294,400 bytes; or shown > 80 MB; or not back under 30 MB within 1 s of a capture or take |
| PERF-209 | (a) time the clipboard is held per read and per write; (b) 200 copy-then-paste cycles of a second process, with and without this program | (a) durations logged in test builds; (b) the second process's failures and open latency | (a) p95 > 10 ms for benchmark text or > 50 ms for a benchmark picture; (b) any failure, or p95 latency more than 5 ms above the baseline |
| PERF-210 | PERF-201 and PERF-202 at 10,000 items (the benchmark mix times five, 129 pictures); UI liveness during a search | as above; `SendMessageTimeout` probes | declared: PERF-201 p95 > 100 ms; PERF-202 p95 > 300 ms; any probe answered after 100 ms |

The 10 ms and 50 ms of PERF-209 and the 300 ms of PERF-210 are declared here before measurement, as 01 did for
PERF-06; a change needs a measurement that forces it.

### 4.3 Windows constraints

| Id | Check |
| --- | --- |
| WIN-201 | C: `place` with the history `SurfaceSpec` on LAYOUT-1 for D-01 to D-06 and D-08, and both specs on equal inputs give the same monitor and each its own centre (CM-01 to CM-03). D: D-01, D-06 |
| WIN-202 | C: thumbnail and preview sizes for 100 % to 250 %, no upscaling. M: CM-04 |
| WIN-203 | C: layout on work areas narrower and shorter than the default (CM-05, D-03). D: the window resized by a test switch still lists, searches and takes |
| WIN-204 | C: a refusing `SummonGate` stops the history summon and nothing else. M: a full-screen program in front |
| WIN-205 | The binary carries no elevation request (checked like the segment-heap manifest test). M: CP-05 |
| WIN-206 | C: CP-13's texts through the store and back. H: a file list with a non-ASCII path and one longer than 260 characters, captured and taken; CP-13 |
| WIN-207 | The existing palette is used; D: the history mode drawn under the three palettes by a test switch, text and background colours differ. M: a look in high contrast |
| WIN-208 | H: after a take the clipboard holds only the item's formats and those the system adds, none of the history-control formats, and no private format. A test searches the sources for any use of the system clipboard-history interface and fails on one |
| WIN-209 | H: the re-registration path driven by posted session and power messages, no double capture. M: lock, switch user, remote desktop reconnect, sleep; a copy after each is captured |

### 4.4 Phases

| Phase | Work | Ends in a check that can fail | Must pass before the next |
| --- | --- | --- | --- |
| 0 | Spikes S1 to S6; the owner's answers to section 3 | Each spike has a number against its line in 1.7 or 1.8; the hidden total with measured values is at most 28 MB | S1 and S2 numbers, or the listed fallback adopted and re-measured |
| 1 | `ft-common` and `ft-win-common` by moving files; `SurfaceSpec` | Every 01 test passes unchanged; the 01 performance run in quick mode is within noise; `cargo deny`; the lock file differs by workspace members only | all of it |
| 2 | `ft-clip-core`: model, pipeline, dedupe, limits, expiry, take rules, settings, readouts | The C tests of CK, CS, CD, CL, CG, CT; a count test that every id of those tables has a test | all C tests of the phase |
| 3 | Store: record codec (pure), log and blob files, sweep, compaction, bitmap reader and writer | C: codec round trips, torn and damaged records. H: CT-03, CT-05, CR-01, a write that fails (REQ-246), a damaged log (REQ-247), a kill between blob and record | no test leaves a readable record unloaded or a deleted text findable in the folder |
| 4 | Clipboard thread and engine thread | H: CK, CS, CD, CP-08, CP-09, CP-13, CT-06, CT-11, CR-01 to CR-05, CR-07; the WIN-208 and WIN-209 checks | CS-01, CS-07 and CS-09 scans; CR-05 in 32 of 32 rounds |
| 5 | Search (reference, fast, differential) and the history session | C: CQ-01 to CQ-31, CN-01 to CN-07, CW-11, CM and D geometry; the differential test; a cost test in the style of 01's `cost.rs` | zero differences; S4's bound met in a release bench |
| 6 | The surface: history mode, drawing, preview, menus, clear dialog, take and paste, hotkey | D: CI, CW, CN-08, CP, CR-06; every 01 desktop test still passes | all D tests three runs in a row |
| 7 | Measurement and report | PERF-201 to PERF-210 as in 4.2; the manual checks; `docs/02-clipboard/report.md` | every row of 4.2 |

Phases 3 and 5 depend only on phase 2 and can run side by side. Gap answers arrive as spec amendments; work a gap
blocks carries its marker until then and is listed at the end of each task, as `AGENTS.md` requires.

## 5. Delivery sequence

Every pull request states its lock-file changes; none adds a registry crate. `Cargo.toml` and `Cargo.lock` are
code-owned, so each of these needs the owner's review for the manifest lines alone.

| # | Title | Contains | Depends on | May touch |
| --- | --- | --- | --- | --- |
| 0 | `docs(02-clipboard): spike results and design` | S1 to S6 numbers, the budget table with measured values, declared values. No code: the spikes are thrown away | the owner's go-ahead | `docs/02-clipboard/` |
| (owner) | spec amendment answering section 3 | new requirements and vectors, `specs/GAPS.md` entries resolved | the owner | `specs/` |
| 1 | `refactor(common): move matching, path keys and placement to ft-common` | file moves, re-exports, `SurfaceSpec`, `surface.rs` with its tests; `ft-win-common` with `util.rs` and the file helpers | 0 | `crates/ft-common/`, `crates/ft-win-common/`, `crates/ft-launcher-core/{Cargo.toml,src/}`, `crates/ft-launcher-win/{Cargo.toml,src/lib.rs,src/util.rs,src/storage.rs}`, `Cargo.toml` (members), `Cargo.lock` |
| 2 | `feat(clip-core): history model and capture rules` | phase 2 | 1 | `crates/ft-clip-core/`, `Cargo.toml` (members), `Cargo.lock` |
| 3 | `feat(clip-core): store records and bitmap reader` | the pure half of phase 3 | 2 | `crates/ft-clip-core/` |
| 4 | `feat(clip-core): search and the history session` | phase 5 | 2 | `crates/ft-clip-core/`, `crates/ft-common/` (the `flat` function made public) |
| 5 | `feat(clip-win): store files, clipboard thread and engine` | the Windows half of phase 3, phase 4, the H kit | 3 | `crates/ft-clip-win/`, `Cargo.toml` (members), `Cargo.lock`, `src/bin/ft-probe.rs` |
| 6 | `feat(app): the history mode of the window` | phase 6 | 4, 5 | `crates/ft-launcher-win/{Cargo.toml,src/app.rs,src/render.rs,src/dialogs.rs,src/lib.rs}`, `crates/ft-clip-win/`, `Cargo.toml` (root package dependencies), `Cargo.lock`, `src/main.rs`, `src/bin/ft-probe.rs`, `tests/desktop.rs`, `tests/desktop/kit.rs` |
| 7 | `test(clip): measurements and report` | phase 7 | 6 | `tests/perf.rs`, `docs/02-clipboard/` |

Pull requests 3 and 4 are independent of each other. None touches `.github/`, `.cargo/`, `deny.toml`,
`rust-toolchain*` or `specs/`.

## 6. Rationale

**Store format.**

| Alternative | Why not |
| --- | --- |
| One JSON file rewritten on every change, as the launcher stores user data | A copy would rewrite the whole index (about 0.6 MB at the benchmark size, far more with inline text), ten times a second under PERF-207; a crash loses whatever the writer had not reached |
| One file per item, text included | 2,000 opens to load at start and 1,600 to build the search text at a summon; the time depends on the file system and its filters and cannot be bounded from here |
| An embedded database | A new crate with compiled C code and a licence to clear; deletion would need a vacuum to take content off the disk (REQ-290) |
| Append-only log with tombstones | Deleted text would stay in the file until a compaction, so every delete would force one |
| **Chosen: a record log with in-place kill, blobs for large bodies** | One sequential read loads it; a change is one small append; a delete zeroes the content at once; damage is confined to a record (REQ-247) |

**Image cache.**

| Alternative | Why not |
| --- | --- |
| Lossless compression through the system imaging component | Smaller on disk, but every dedupe confirmation, validity check and take would decode; a 64 MB picture would take longer than the hide budget allows; the codec enters the identity path |
| Pixels kept in memory | 8.3 MB per benchmark picture against a margin of about 5 MB |
| Hash only, no pixel compare | Exact identity (REQ-223) would rest on a hash |
| **Chosen: raw BGRA with a checksum, plus a small thumbnail file** | Exact, streamed with a row buffer, validity is one pass, disk use is bounded by the user's image total limit and reported (REQ-298) |

**Where the index lives while hidden.**

| Alternative | Why not |
| --- | --- |
| Everything in memory, bodies included | Up to 9.6 MB of text at the benchmark size, unbounded beyond it |
| Nothing in memory, the log read at every capture and summon | Every copy would read the log to dedupe; PERF-201 would depend on the disk |
| A memory-mapped store | Mapped pages are outside `PrivateUsage`, so the budget would be met by the choice of metric; the working set would still hold the store, and compaction under a mapping is fragile |
| The launcher's full name index for every text | 179 MB (computed, 1.5) |
| **Chosen: metadata, hash and a short summary per item in memory; bodies on disk; search text built at summon and dropped at hide** | 0.7 MB at the benchmark size, about 3.4 MB at the largest setting (computed), and the 129-image test adds kilobytes |

**Window sharing.**

| Alternative | Why not |
| --- | --- |
| A second top-level window with its own render target | "Never both shown" becomes a rule to enforce across two windows' activation messages; the launcher's rasterizer keeps a 6.2 MB block once it has drawn (measured, report 2a), and whether a second target brings a second block is unknown, which alone could use the whole margin; two edit controls, two input-method contexts |
| A second window drawn with plain GDI | A second drawing stack for text, marks and scaling, against WIN-201's "all of WIN-01 to WIN-09" |
| A separate process for the history | PERF-208 counts the whole program, and two processes pay the runtime twice |
| **Chosen: one window with two modes** | The invariant of REQ-255 holds by construction; origin tracking (REQ-287) is one field; one target and one edit control; 03's entry from the input window is a mode switch. Cost: `app.rs` is changed, guarded by the 01 desktop tests, and the larger target must be measured (S2) |

**Other decisions.** Sequence numbers over a marker format for own writes: a marker would be visible to other
programs (WIN-208) and absent after another program rewrites the clipboard. A separate clipboard thread over the UI
thread: a read can wait on the source application. Disk before memory on every change: REQ-246 and REQ-290 then hold
without a recovery path. A fast search path checked against the reference path, over a second matcher: the rules stay
in one place (REQ-266).
