# 02-clipboard: implementation plan

A plan for `specs/02-clipboard.md` (final 2). It names requirements and vectors by the spec's ids; "01" means
`specs/01-launcher.md`. Inputs: `specs/`, this repository, the crates in `Cargo.lock`, and reference documentation of
the Windows API and of those crates. No implementation code exists yet. Every number is labelled **measured** (with
where), **computed** (from stated sizes) or **guess** (to be replaced by a spike, section 1.8). MB is the spec's unit,
1,048,576 bytes, throughout; the 01 report uses the same unit (`tests/perf.rs` divides by 1,048,576).

The design in one paragraph: the history lives on disk; while the windows are hidden the process keeps only a small
index of it (about 0.75 MB at the benchmark size). A clipboard thread reads and writes the system clipboard, an engine
thread owns the index and the files, and the existing launcher window gains a second mode, so the history window and
the input window are one top-level window that is never in both modes. Search reuses the launcher's matcher unchanged
through a shared crate. No new third-party crate is needed.

**Decided by the owner:** one window with two modes; images stored as raw BGRA; the phase 0 prototypes, with a hidden
total of at most 28 MB as their gate; delayed rendering of images if S1 shows that the pixels of a taken image stay
charged to the process. S1 showed it, so images are written by delayed rendering, answered with a `CF_BITMAP` from
`CreateBitmap` (`docs/02-clipboard/design.md`, section 3). Section 3 names the clauses of final 2 that answer the ten
questions this plan raised.

**Phase 0 is done.** Its results are in `docs/02-clipboard/design.md`. Four spike lines failed (S1 to S4); this plan
states the fallback each adopted and points to the design.md section with the measurement. The hidden total measured
24.05 MB, under the owner's 28 MB gate (design.md, section 10).

## 1. Architecture and memory strategy

### 1.1 Crates and modules

The workspace grows from two library crates to six. Pure crates carry `#![forbid(unsafe_code)]` and build on any OS.

| Crate | Kind | Holds |
| --- | --- | --- |
| `crates/ft-common` (new) | pure | Moved out of `ft-launcher-core` without change: `text.rs`, `reading.rs`, `name.rs`, `matcher.rs`, `pathkey.rs`, `placement.rs`, and the types `Hotkey`, `SummonPosition`, `SummonGate`. New: `SurfaceSpec` (a window's logical size, so `place` no longer reads the launcher's constants) and `surface.rs` (1.6; lands with pull request 6) |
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
| `Entry` | `id`, `kind`, `zone`, `order: u64`, `last_used: i64` (wall clock, ms, for display and expiry), `source: SourceId`, `hash: u64`, `body: BodyRef`, `add_at` and `paths_at` (log offsets of its content-bearing records, 1.3), `size` (text: UTF-16 units, UTF-8 bytes, code points; image: width, height; files: path count, files, folders, unknown), `summary` (text: at most 96 UTF-16 units from the first character that is not white space; files: first name; image: none). 128 bytes plus the summary (computed: the fields 8-byte aligned, rounded up) | REQ-202, REQ-259 to REQ-263 |
| `Kind` | `Text`, `Image`, `Files` | REQ-216 to REQ-218 |
| `order` | A logical counter raised on every copy, take, pin and unpin. The zone order is by `order` alone, so clock changes cannot reorder (REQ-227) | REQ-227 |
| Zones | `pinned: Vec<ItemId>` in pin order, first pinned first; `normal: Vec<ItemId>` by `order`, most recent first. The list shown is `pinned` then `normal`, each filtered by "not expired at this instant", then by type filter and query | REQ-227, REQ-234 |
| `BodyRef` | `InlineText { offset, len }` (text up to 8 KiB, in the log), `Blob` (larger text, image pixels), `InlinePaths` (file list, in the log) | 1.3 |
| `TextBody` | UTF-16 code units exactly as read up to the terminator, so unpaired surrogates survive (REQ-220, REQ-238); each such unit is shown in summary and preview and put in the search name as U+FFFD, and an unpaired unit of Q becomes U+FFFD before matching (REQ-220, CQ-33); it is stored, compared, counted and taken as read. No `Debug`, no `Display`, no `Serialize` | REQ-220 |
| `ImageBody` | width, height, 32-bit BGRA rows top-down, uncompressed. When the source's header declares no alpha channel (no alpha mask), its fourth byte is padding, the picture is fully opaque, and the reader stores 255 there, so every picture has one layout and that byte never enters equality (REQ-221, REQ-223, CD-14). Metered size = width × height × 4 | REQ-221, REQ-240 |
| `FilesBody` | every path in copy order, repeats included, each with `File`, `Folder` or `Unknown`; `Unknown` for a path missing at copy time and also when the kind cannot be read within the declared existence-check deadline; the copy is still collected, and an `Unknown` path is never shown or handled as a folder anywhere (REQ-216). A path with no last segment is named by its whole root in normal form: a drive root as `D:\`, a share root as `\\server\share` without the trailing backslash, letter case as copied (REQ-262, REQ-267, CQ-32) | REQ-216, REQ-242, REQ-262 |
| `SourceId` | index into an interned table of application display names; index 0 is 未知来源 | REQ-202 |
| `ClipSettings` | `record: bool` (on), `hotkey: Hotkey` (`Alt+Shift+V`), `max_items` (2,000; 1 to 10,000), `retention_days` (90; 1 to 3,650), `text_limit_bytes` (1,048,576; 1 to 4 MB), `image_limit_bytes` (64 MB; 1 byte to 256 MB), `image_total_bytes` (1,024 MB; 1 byte to 8,192 MB), `file_list_limit` (100; 1 to 1,000), `default_take` (`Paste`). All byte limits are stored in bytes, so every value of chapter 4 can be set. Stored in `clipboard.json` in the data folder, watched and applied without a restart like the launcher's settings; also reachable in process for 04 | REQ-297 |
| `Readouts` | `total`, `text`, `image`, `files`, `pinned`, `image_metered_bytes`, `disk_bytes` (sum of the lengths of the log and blob files, kept as a running total). Counts cover every item not expired at the instant of the call, whatever the window's filter | REQ-298 |

**Identity and deduplication keys (REQ-223).** The key finds candidates; equality is always confirmed on content.

| Kind | Key (`hash`) | Confirmation | Notes |
| --- | --- | --- | --- |
| Text | 64-bit hash of the UTF-16 units | unit-by-unit compare with the stored body | no folding of any kind (CD-03, CD-04) |
| Image | 64-bit hash of width, height and the stored BGRA rows (padding already set to 255) | streamed compare with the stored pixel blob | a blob that is missing or fails its checksum cannot confirm, so an invalid item never dedupes (REQ-230, CI-03) |
| Files | 64-bit hash of the sorted set of `PathKey`s | set compare of `PathKey`s; two spellings that differ only in letter case and both exist are checked against the file system (same volume and file index) before they count as one | order not counted (CD-09); kind change keeps the item (CD-12); spellings that differ only in letter case or separators and neither of which exists: the same path, one item (REQ-223, CD-13) |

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
| 5 admit | `RawCopy`, index, limits | a new image whose metered size plus the pinned images' sum exceeds the image total: stop. Else persist and add at the front, then remove in the one order REQ-232 gives: expired normal-zone items, then normal-zone images from the back until the image sum fits (REQ-241), then normal-zone items from the back until the count fits | `ImageQuota`, `StoreFailed` (REQ-246), or `Added { evicted }` (REQ-241, REQ-232, CG-18) |

`Decision = Off | Sensitive | Unsupported | Blank | TooLarge | Refreshed | ImageQuota | StoreFailed | Added`. Only
`Refreshed` and `Added` change the history.

**The take outcome (2.10).**

| Step | Shape | Meaning |
| --- | --- | --- |
| request | `Take { id, mode: Paste or CopyOnly }` | from Enter, double click, menu or key |
| engine check | `Refused(ImageUnavailable or AllPathsGone or Gone)` | nothing written, window stays, notice, item untouched (REQ-243, REQ-245, REQ-286) |
| write | `Busy` after the 500 ms write deadline | nothing written, no paste, window stays, notice, item untouched (REQ-286, CP-14) |
| write | `Emptied` | the clipboard was emptied, then a format could not be set: the clipboard is left empty (1.4), no paste is sent, the window stays shown, a notice says the write failed, the item's time and position are unchanged; the emptying is not a copy, adds no item and changes none (REQ-286, CP-17) |
| write | `Written { skipped_paths }` | the item is refreshed as REQ-229 says; the window hides; a notice when paths were skipped (REQ-245) |
| after `Written`, mode `Paste` | `Sent` or `NoOrigin` | `Sent`: the origin window has the foreground and got one paste chord. `NoOrigin`: no input is sent, notice 已复制，请手动粘贴 (REQ-282). A paste the origin ignores is `Sent` and is not detected (REQ-283) |

REQ-286 lists the unsuccessful takes; `Written` followed by `NoOrigin` is not among them, so it refreshes the item.

### 1.3 On-disk layout

Everything is under `<data folder>\clipboard\`; the settings file `clipboard.json` sits beside the launcher's files.
The data folder is the launcher's (`%LOCALAPPDATA%\FinalTools\launcher`, or `--data-dir`), per user, local (REQ-299).

| File | Content | Written |
| --- | --- | --- |
| `history.log` | Records. Header: sync mark, kind, live or dead, item id, payload length, header checksum; then the payload and its checksum. Kinds: `Add` (all metadata; text up to 8 KiB and file paths with kinds inline; the ids this addition evicts), `Refresh` (id, order, time; the source when a copy caused it; for a file item refreshed by a copy, every path in the new order with its new kind, REQ-225, REQ-226), `Pin`, `Unpin` (the ids it evicts, REQ-289), `Remove` (ids and cause: delete, clear, expiry, lowered limit), `Source` (interned name), `State` (remembered window position) | appended by the engine thread, one record per change, flushed before the index changes |
| `blobs\<id>.txt` | text above 8 KiB, UTF-16LE | temp file, then rename |
| `blobs\<id>.px` | header (id, width, height, pixel checksum) and raw BGRA rows | temp file, then rename |
| `blobs\<id>.th` | thumbnail, at most 256 px on the long side, aspect kept, raw BGRA | temp file, then rename; rebuilt from `.px` when missing |

An item's **content-bearing records** are its `Add` and its newest path-bearing `Refresh`; the index keeps both
offsets (`add_at`, `paths_at`). **Killing** an item: zero the payloads of those records, flush, rewrite their headers
as dead, delete its blob files. Every step is idempotent, and the payload is zero before any header changes.

| Event | What happens |
| --- | --- |
| Order of a capture | blob files first, then the `Add` record, then the index changes and the UI is told. The history changes only after the append succeeded |
| Refresh by a copy | the `Refresh` record, then the index. For a file item the previous path-bearing `Refresh` is then killed, so no item has more than two content-bearing records |
| Restart (REQ-207) | an item is its `Add` with every later `Refresh`, `Pin` and `Unpin` applied in log order; its paths and kinds come from its newest path-bearing record. CD-09 and CD-12 are also run across a restart (H) |
| Removal (delete, clear, eviction, expiry, a lowered limit) | **Intent first.** One record names every id before any is touched: the `Remove` record, or the evict list of the `Add` or `Unpin` that causes the removal. It is appended and flushed; the index drops the ids at once, so the list changes immediately (REQ-290); then each item is killed in turn. Declared times: 2 s for a delete, 10 s for a clear, while running |
| Recovery of an interrupted removal | The loader already reads every record. An id named by any intent is never loaded. It is **unprocessed** while one of its content-bearing records is still live, or its payload fails its checksum under a valid header, or a blob file with its id exists (one listing of `blobs\`). The loader kills the unprocessed ones before the clipboard thread starts and before the window can be shown. Kills are idempotent, so a crash during recovery is finished at the next start; no progress record is needed |
| Crash mid-write | A torn header fails its checksum and the loader resynchronises on the next sync mark, so later records load (REQ-247). A torn payload under a valid header is attributed to its id: skipped, or killed when an intent names the id. A blob with no `Add` record is an orphan and is deleted by the start-up sweep. An `Add` whose blob is missing is an invalid image (REQ-243) or, for large text, a record that is dropped |
| Full disk, unwritable folder (REQ-246) | The blob write or the append fails; a partial append is cut back to the old length; the outcome is `StoreFailed`; clipboard and history are untouched. The user learns of it from a status line in the history window and, for the first failure of a streak only, the non-focus notice window; never a dialog per copy |
| Partly unreadable store (REQ-247) | Each record stands alone. Unreadable records are skipped and counted in the log (counts only); the file is kept, the program starts and captures. A file that cannot be opened at all is set aside by the first successful write, as the launcher does |
| Missing or damaged pixel blob (REQ-243) | Validity = file present, expected length, header matches, pixel checksum matches. Checked for the rows on screen in the background after a summon, for the highlighted item when its preview is decoded, and before every take. An invalid item shows 图片不可用 in row and preview, refuses takes, can be deleted, still counts in the image sum and obeys capacity and expiry |
| Expiry | A removal as above. REQ-234 makes expiry irreversible from the first view (list, search, readout) in which the item was absent because it had expired (CL-10). The engine appends the `Remove` intent the first time it finds the item expired: its timer, a view, a readout, a take or the load, so never later than that view. For an item no view has hidden yet, REQ-234 leaves open whether a clock set back brings it back; the plan does not rely on either answer. A one-shot timer for the earliest expiry (re-armed on change and on a clock change; no periodic timer): content is deleted within 60 s of the instant it expires while the program runs, otherwise at the next start |
| Several removal rules in one change (a capture, an unpin, a settings change) | One order for all three (REQ-232, REQ-237, REQ-289, CG-19): expired items, then normal-zone images until the image total fits (REQ-241), then normal-zone items until the count fits; each step from the end of the normal zone, pinned items untouched. There is no limit on total disk use, so no further step. A settings change writes one intent per step |
| Compaction | When dead and superseded records exceed half of the log (and at start when above a quarter), and no intent is unprocessed, the engine writes a new log, one `Add` per live item with its current state and paths, and renames it over the old one. Deleted content is already zeroed, so compaction carries no deadline |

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
only thread that opens the clipboard, for reads and writes alike. `clip-engine` (new, permanent): owns the index and
the files. `clip-search` and `clip-preview` (new, alive only while the history mode is shown). A read that waits on a
slow source application therefore never blocks the hotkey.

| Topic | Design |
| --- | --- |
| Event driven (REQ-201, PERF-206) | `AddClipboardFormatListener` on the message-only window; work starts only on `WM_CLIPBOARDUPDATE`. No polling and no timer while idle |
| Telling writes apart (REQ-209, REQ-285, 1.3 of the spec) | By the clipboard sequence number read right after `CloseClipboard`, before the thread handles any message, and by a check that the clipboard owner is the io window (below; S3, design.md section 5). No marker format is put on the clipboard, so a take looks like any copy (WIN-208) |
| Start, switch off and on (REQ-205, REQ-208) | At start and when recording is switched on, the last handled number is set to the current one: what is already there is not captured (CR-02, CR-04) |
| Delete and clear (REQ-291, REQ-295) | They do not touch the clipboard and produce no update, so nothing is captured again (CT-06) |
| Contention on read (REQ-204) | `OpenClipboard` is retried on a timer message at 0, 5, 10, 20, 40, 80, 160, 320 ms and then every 100 ms up to the declared 800 ms. A number that changes meanwhile restarts the read for the new content with a new deadline. Past the deadline the copy is given up silently (CR-07) |
| Contention on write (REQ-286) | The same schedule up to the declared 500 ms; the window stays shown while waiting; `Busy` after it. `EmptyClipboard` waits on the previous owner and took 5.0 s against an owner that handles no messages (S3); that wait is inside one call and can pass the deadline |
| Not holding the clipboard (PERF-209) | While open: list formats, stage 1 to 3, lock and copy the bytes out, close. No file access, no hashing, no decoding, no call into another thread while open. An oversized content is refused from its header or a bounded scan and never copied. A write prepares all bytes before opening; an image is put as a delayed `CF_BITMAP` (below). The io window handles its messages promptly: another program's `EmptyClipboard` waits on it |
| Image render on request (S1, design.md section 3) | `WM_RENDERFORMAT` and `WM_RENDERALLFORMATS` on the io window: read the item's pixel blob, make a 32-bit `CF_BITMAP` with `CreateBitmap` from the stored BGRA rows, set it. This is the one file read made while a clipboard is open (the reader's). A global `CF_DIB` block is not used: it stays charged to this process (+7.95 MB) until another program replaces the clipboard |
| 20 copies at 0.1 s (PERF-207, REQ-203) | The read is the only step tied to the clipboard and takes microseconds for short text; the result is queued to the engine in arrival order with its sequence number. Engine work (hash, append) cannot delay the next read. A change of number without a queued update at a summon triggers one catch-up read |
| Lock, sleep, remote desktop (WIN-209) | The window registers for session notifications and handles power resume. On unlock, reconnect, switch back and resume the listener is removed and added again and the sequence number compared; a difference runs the normal pipeline once. Being keyed by number, this cannot capture twice. Whether re-registration is needed at all is the owner's S8 trial, not run in phase 0 (design.md section 11) |
| Formats read | Files: the file-drop format. Text: Unicode text up to its terminator (the system supplies it from other text formats). Image: the device-independent bitmap formats, decoded by the pure reader for uncompressed and bit-field layouts; any other layout through the bitmap handle and `GetDIBits`. A bitmap means one of `CF_BITMAP`, `CF_DIB`, `CF_DIBV5`, the system's synthesised ones included; a picture present only in a registered format such as `PNG` is not one, so such content is text when it has non-blank text and otherwise not collected (REQ-217, CK-18), and no decoder is needed |
| Formats written (REQ-281) | Text: Unicode text only (CK-02). Image: `CF_BITMAP` by delayed rendering (S1); readers that ask for `CF_DIB` or `CF_DIBV5` get the system's synthesised copy, pixels and fourth byte unchanged (design.md section 3). Whether real editors paste it right is S7's, with CP-08 and CP-09 (section 3). Files: the file-drop format of the paths that exist plus the preferred drop effect "copy" (CP-11) |
| Source application (REQ-202) | Foreground window at the time the update is handled → process → the file description of its executable, else the file name; 未知来源 when it cannot be read. Display is the name only (no icon), which keeps icons out of the memory budget |

**Own writes: the exact boundary.** Every write runs on `clip-io` as one sequence: `OpenClipboard` on the io window,
`EmptyClipboard`, one `SetClipboardData` per prepared format, `CloseClipboard`, then at once, before the thread
handles any message, `GetClipboardSequenceNumber` into `own` and the pair (`own`, purpose) put in the thread's table.
The number must be read after the close: `CloseClipboard` adds one number per format the system synthesises (3 for
text, 2 for a DIB), so a number read before it is never the one the listener sees (S3, design.md section 5). No
other program can complete a write between the close and the read: its `EmptyClipboard` waits on the io window, the
previous owner, which handles no message in between (0 of 100 rounds changed the number). Purposes: a take or a 05
borrow (its restore included) is ignored; a write another FinalTools module makes at the user's request
(`copy_for_user`, REQ-209) is captured with the source FinalTools. On `WM_CLIPBOARDUPDATE` the thread reads the
current number `n` and the clipboard owner: `n` equal to the last handled is dropped; `n` in the table, or an owner
that is the io window, is handled by its purpose; any other `n` is another program's copy and runs the pipeline. Both
rules were right in 200 of 200 race rounds; the marker-format fallback is not used.

**A take that emptied the clipboard and then failed (REQ-286).** When a `SetClipboardData` fails after
`EmptyClipboard`, the thread calls `EmptyClipboard` again, so none of the item's formats stays, then closes and
registers the number read right after `CloseClipboard` as ignored, exactly as for a successful take. The clipboard is
left empty, the one change REQ-286 allows; the update for it is dropped, so no item is added or changed. The outcome
is `Emptied` (1.2).

**Another program writing after our close.** It can complete its write only after our number is registered, so its
write raises the number past `own` and makes it the owner. The update handled next reads `n ≠ own`, reads that
program's content and captures it as its copy, with its source; our own content is never read back. The later update
for the same `n` is dropped as already handled. Entries of the table at or below the last handled number are
discarded. Listener and writer share one thread, so the table needs no lock; S3 saw no update dispatched inside a
write. Another program's delayed content gives a second update with identical content when that program exits; it
reaches the pipeline as a copy and dedupe decides (design.md section 5).

### 1.5 Search in bounded memory and time

A full `IndexedName` costs 88 bytes plus 56 per character (01 design, section 3). For 1,600 texts of 2,000 characters
that is 179,340,800 bytes, 171 MB (computed), so the launcher's "index every name once" cannot be used. The plan
keeps the matcher as the only definition of a hit and bounds the work around it.

- **Reference path.** `hit_ref(q, item)`: build `IndexedName::new` for each search name of REQ-267, call
  `match_name`. Every CQ vector is tested against this path.
- **Fast path**, required to give the same answer as the reference path for every input:
  1. *Literal.* Per search name, the folded text without white space (`flat`, the same function `IndexedName::new`
     uses, exposed by `ft-common`). `flat.contains(q.key)` is the literal form of REQ-42 and REQ-48 exactly as
     `matcher::literal` tests it. Built on the search worker when the history mode is shown, dropped at hide.
  2. *From the start.* The other forms start at the first character of N (REQ-82), and each character of Q uses up
     at least one unit of N (REQ-43 to REQ-46). The worker caches `IndexedName` for a head of the name: its shortest
     prefix holding 24 word starts or Han characters, at most 64 characters. When the head holds more such starts
     than Q has characters, the forms other than the literal one give the same answer on the head as on the name,
     so `match_name(q, head)` is used. Otherwise the worker builds a head sized to the query, for this search only:
     the shortest prefix of 128 characters, doubled until it holds more units than Q has characters, dropped after
     the search. The reference path decides only when the name is no longer than such a prefix. A fixed head sent
     every query of 24 or more characters to the reference path, up to 646 ms per key; the query-sized head's worst
     key was 20.85 ms, with hit sets equal to the reference path (S4, design.md section 6).
  3. A first-unit filter skips step 2 for names whose first character cannot begin Q.
- **Differential test.** A core test runs both paths over generated names and queries (all character classes, long
  runs, characters outside the basic plane, every query of the CQ tables and of 01's M, H, X and Y tables, every
  prefix of each) and fails on any difference. It is the guard when 01's rules are amended.
- **Marks (REQ-270).** For the rows on screen the worker returns the characters to mark: the first literal occurrence
  when the literal form hits, else the `highlights` of the match from the start. The summary shows the fragment
  around the first mark when it lies outside the REQ-260 range; a file item shows the first name that hits.
- **Staleness (REQ-272).** Each request carries a generation; the UI applies only the newest (01's REQ-53).
- **Bounds.** `flat` cache at most 16 MB, most recent items first; a text beyond it is folded from disk in 64 KiB
  pieces during each search. Head cache at most 8 MB. Both are budgeted at their caps (1.7); query-sized heads live
  for one search and are not cached. Worst case: many long names that begin with one unbroken run of lower-case
  letters hold few units, so their query-sized head grows to the whole name; the UI stays live because search is off
  its thread (PERF-210).

### 1.6 The history window

One top-level window, two modes. The window, its edit control, its render target, the hotkey handling and the
remembered "previous window" already exist in `ft-launcher-win::app`; the history is a second mode of that surface.

| Topic | Design | Requirement |
| --- | --- | --- |
| Never both shown | `surface.rs` (pure, `ft-common`): state `Hidden`, `Launcher` or `History`, plus `origin`. A hotkey for the other mode is one step: the current session is told to hide without giving the focus back, the surface is re-laid out and moved, the other session is summoned. There is no instant with two windows because there is one window | REQ-255 |
| Origin window | Set when the surface leaves `Hidden`: the foreground window at that instant unless it belongs to FinalTools; kept across mode switches; cleared at hide. Both modes give the focus back to it | REQ-287, CP-15, CW-06 |
| Hotkey | A second `RegisterHotKey` id on the same window. Default `Alt+Shift+V`. A failure shows the launcher's notice (REQ-05). A settings change that would make the two hotkeys equal is refused with a notice; the earlier value stays (section 3) | REQ-248, REQ-249 |
| Toggle, Esc, click elsewhere | The launcher's paths: toggle and Esc on empty text restore the origin; deactivation hides, except while the window's own menu or dialog is open | REQ-251 to REQ-253 |
| Each summon | Text empty, filter 全部, first row highlighted; nothing kept from the last time | REQ-250 |
| Placement | `place` with the history `SurfaceSpec`: 760 × 480 DIP (W = 760). The launcher's "summon position" setting is read; the remembered position is the history mode's own, stored in `history.log`. In the foreground-window mode the target screen is that of the window in the foreground just before the summon (section 3) | REQ-257, WIN-201, CM-01 to CM-03 |
| Small work areas | Narrower than 760 DIP: the preview pane is dropped and the list takes the width. Shorter than 480 DIP: fewer rows | WIN-203, CM-05 |
| Layout | Input row with four filter chips; list of 44 DIP rows (type mark, summary, source, time, pin mark, a rule between the zones) on the left; preview on the right; a status line | REQ-259 to REQ-263 |
| Keys | Enter: default take. Ctrl+Enter: paste. Shift+Enter: copy only. Ctrl+P: pin or unpin. Ctrl+D: delete. Tab and Shift+Tab: filter. Apps key or Shift+F10: item menu. Ctrl+M: window menu with the four clear commands. None is a single key that edits the search box | REQ-269, REQ-275 to REQ-278 |
| Paste and held modifiers | After `Written`: hide, give the foreground to the origin, wait up to 500 ms for it to be the foreground, then read the physical state of both Shift, Ctrl, Alt and Win keys. A modifier can still be down: the summon chord's Alt and Shift when Enter follows quickly, any key during a double click or a menu choice. For each held modifier other than Ctrl, inject its key-up; before an Alt or Win key-up, inject one neutral key event (the unassigned virtual-key code 0xE8, pinned by S5; without it a Win release opened the Start menu and lost the paste, design.md section 7) so the release opens no menu bar and no Start menu. Then Ctrl down unless it is physically down, V down, V up, and Ctrl up only if it was injected. A copy-only take with Alt or Win held injects the neutral event alone, so the user's later release triggers nothing in the origin | REQ-280, REQ-284, CP-07 |
| Clear | A small dialog owned by the window (the alias prompt's pattern) with a check box 同时移除置顶项, off by default | REQ-292, REQ-293 |
| Change while shown | The engine publishes the new zone lists; the session keeps the highlight on the same `ItemId`, else the next, else the previous | REQ-258, CW-10 |
| Preview | Text: only the lines in view are laid out, a logical line longer than 4,096 UTF-16 units in pieces of 4,096 that never split a surrogate pair (S6, design.md section 8). Image: the thumbnail at once, then a copy scaled on the preview worker to the pane's pixels, never above the original size, before it reaches Direct2D: Direct2D never scales a full-size picture (S2). Scaled from the stored pixels to the monitor's pixels, so no system stretching | REQ-263, PERF-203, WIN-202 |
| Hide from the history mode | **Departure from S2's fallback (phase 6b):** the render target is let go and the Direct2D factory replaced by a new one, with no 1 × 1 frame. The factory keeps the software rasteriser's scratch, one 932,576-byte block for each thread-pool worker that drew text and a block of its own; the 1 × 1 frame does not give them back (27.27 to 30.29 MB hidden after a history view of twelve texts), a new factory does (14.79 to 15.07 MB). The next frame in either mode is drawn cold. Only at a hide from the history mode, not at the launcher's hides (S2, design.md section 4 and its 6b addendum) | PERF-208 |
| Pin limit | 100 | REQ-236 |
| Do-not-disturb | The existing `SummonGate` is asked for this mode too | WIN-204 |

### 1.7 Memory budget

Metric: `PrivateUsage`, as 01 declared; the working set is reported beside it. 30 MB = 31,457,280 bytes.
The hidden rows below are design.md section 10's, measured in phase 0 on the 01 benchmark catalog; where they and
this section ever differ, design.md wins.

**Hidden, benchmark size (2,000 items, 100 images of 1920 × 1080).**

| Structure | Bytes | MB | Label |
| --- | --- | --- | --- |
| Launcher hidden after the 01 memory steps ("hidden again", 1.5 s after the hide), the largest of 3 runs | — | 22.93 | measured (S2, launcher-only arm). Private bytes fall by 4.0 MB in the next 5 s, so the 01 report's 22.60 was sampled before that drop |
| Index, texts: 1,600 × (128-byte entry + 208 bytes of summary: 96 units and a heap header) | 537,600 | 0.51 | computed |
| Index, files: 300 × (128 + 96) | 67,200 | 0.06 | computed |
| Index, images: 100 × 128. No pixels, no thumbnail | 12,800 | 0.01 | computed |
| Maps by id and by hash: 2 × 4,096 buckets × 17 bytes; zone lists 2,048 × 8 | 155,648 | 0.15 | computed |
| Source name table: 100 names × 200 bytes | 20,000 | 0.02 | guess |
| Two permanent threads, two more modules: 0.75 MB / 26 stacks and 1.27 MB / 87 modules, two of each | — | 0.09 | computed from measured averages (report 2a); that the new ones are average is a guess |
| Residue of the history mode, with the hide of 1.6 (factory replaced; departure, 6b) | — | 0.36 | measured (6b): the launcher used after a history view of twelve texts, 6.5 s after its hide, against the same run's launcher alone: −0.02 to +0.36, 5 runs; with S2's 1 × 1 frame instead, hidden right after the history view was +8.45 to +11.25 above the launcher alone, 3 runs |
| An image this program put on the clipboard, delayed `CF_BITMAP`, after a paste | — | 0.03 | measured (S1): +0.01 to +0.03; a global `CF_DIB` would keep 7.95 |
| `flat` cache, head cache, query-sized heads, text bodies, thumbnails, preview pixels, worker threads | 0 | 0 | by design: dropped at hide; pixel buffers come from `VirtualAlloc` and go back at `VirtualFree` |
| **Total** | | **24.16** | measured 23.32, computed 0.82, guess 0.02; 3.84 MB under the owner's 28 MB gate, 5.84 MB under 30 MB |

S1 settled the branch: with a `CF_DIB` the pixels stay charged (31.97 MB); with the delayed `CF_BITMAP` adopted they do
not. **The first 4.5 s after a hide from the history mode**, phase 7's to sample under PERF-208 at the benchmark size:
after the full 01 sequence and a history of twelve texts, 6b measured 23.54 to 23.81 MB at 1.5 s (9 of 10 runs; 15.05 in one), about
24.7 MB with the index rows (computed), and 14.98 to 15.25 MB from 4.5 s (design.md sections 4 and 10).

**From 100 to 129 images.** The default image total, 1,073,741,824 bytes, holds 129 benchmark pictures
(1,069,977,600 bytes). Each image adds at most one entry, two map slots and one list slot: 128 + 2 × 17 + 8 = 170
bytes (computed), 4,930 bytes for 29, against the allowance of 8,294,400. The maps do not grow (4,096 buckets hold up
to 3,584 items). At 2,000 items the 29 images evict 29 older normal-zone items, so the real change is smaller; the run
records the entry mix after eviction. Repeated runs of one build differ by up to 0.6 MB (measured, report 2a), far
below the allowance, so the difference can be measured.

**Shown.**

| Structure | Bytes | MB | Label |
| --- | --- | --- | --- |
| Hidden total | — | 24.05 | above |
| Window shown: target, text layouts | — | 6.90 | measured for the launcher: 29.50 shown against 22.6 hidden (report, section 2) |
| `flat` cache at its cap. The benchmark's worst case, 1,600 × 2,000 characters outside the basic plane at 4 UTF-8 bytes, is 12,800,000 bytes and fits under it | 16,777,216 | 16.00 | cap |
| Head cache at its cap | 8,388,608 | 8.00 | cap |
| 32 thumbnails of at most 192 × 108 px, each also held by the renderer: 32 × 192 × 108 × 4 × 2 | 5,308,416 | 5.06 | computed |
| Preview image at the pane's size (880 × 800 px at 200 %), twice | 5,632,000 | 5.37 | computed |
| Text preview of a 1 MB text | — | 4.95 | measured (S6, design.md section 8) |
| Two worker threads; two 64 KiB read buffers and their 128 KiB folded copies | — | 0.44 | computed from measured stack average |
| **Total** | | **70.77** | against 80 MB; margin 9.23 MB |

Transient: capturing or taking an image holds one copy of its pixels (7.91 MB for the benchmark image, up to 64 MB at
the single-image limit) until the blob is written or the clipboard closed; PERF-208 allows it within PERF-205's 1 s,
and the PERF-208 run samples within that second (4.2).

### 1.8 Unproven, and the smallest prototype for each

Throw-away programs, as 01's spikes were; their results are in `docs/02-clipboard/design.md`. The last column is
the outcome.

| Id | Unproven | Smallest prototype | If it fails | Outcome |
| --- | --- | --- | --- | --- |
| S1 | Whether pixels handed to `SetClipboardData` stay charged to this process afterwards | Put a 1920 × 1080 bitmap (7.91 MB) on the clipboard, read `PrivateUsage` and working set before and 1 s after closing, 10 runs | Delayed rendering for images (decided by the owner): render from the blob on request and when clipboard ownership ends; S3 is then rerun with it | Failed: a global `CF_DIB` stays charged, and delayed `CF_DIB` after a paste. Adopted: delayed rendering answered with `CF_BITMAP` from `CreateBitmap`; S3 rerun with delayed formats (design.md 3) |
| S2 | Hidden private bytes after the surface was used at history size, and whether it keeps a second rasteriser block | The launcher binary with the history size forced: draw 10 rows and a 1080p bitmap, hide, run the 01 memory steps in the probe build. Renderer diagnostic: the memory probe lists private allocations of 4 MB or more outside the heaps. **Fails** when there is more than one such block, or when hidden private bytes exceed the launcher-only run by more than 1.5 MB (the budget line) | Shrink the target at hide; else release it at hide for this mode; re-measure | Failed: 13.11 MB residue; shrinking or releasing alone did not help. Adopted: shrink to 1 × 1 and one frame at a history-mode hide, preview scaled to the pane (design.md 4). **Departure, 6b:** the real history frame left the rasteriser's per-worker scratch that the 1 × 1 frame does not give back; the factory is replaced at a history-mode hide instead (1.6; design.md 4, 6b addendum) |
| S3 | Sequence numbers: the number read before `CloseClipboard` is the one the listener sees; no update is dispatched before registration; no second update from reading a delayed format | A listener that logs number, owner and formats. (a) 20 copies at 0.1 s with a second process holding the clipboard 50 ms at random. (b) **Racing writer:** a second process spins on `OpenClipboard` and writes `rival-k` the instant it gets it, while this program takes an item, 200 rounds. Pass: in every round `rival-k` is captured once with the rival's source, the taken item is only refreshed, nothing of our own content is captured, and in rounds the rival lost the listener sees exactly the registered number | A registered marker format on own writes (costs the WIN-208 argument); re-registration on every summon | Failed: the number read before the close is never the one seen. Adopted: the number read right after `CloseClipboard` and the owner check (design.md 5) |
| S4 | Search cost: `IndexedName::new` per 2,000-character name; the fast path over the benchmark history per key | A bench in the style of `examples/bounds.rs` | Smaller heads, a larger literal share, a looser PERF-210 declaration | Failed: up to 646 ms per key. Adopted: a head sized to the query (design.md 6) |
| S5 | Focus back to the origin, then one paste, with modifiers held | Against the editor probe and Notepad: Enter, Ctrl+Enter and a menu choice with Shift, Alt, Win, Alt+Shift or Ctrl held, paste and copy only, 20 runs each; pins the neutral key code | Wait for the foreground change event before sending | Kept: 840 of 840; neutral key 0xE8 (design.md 7). A RichEdit window stood in for Notepad |
| S6 | Laying out a 1 MB text preview, one line of 1,048,576 characters included | A window that lays out the lines in view only; time and private bytes | A plain multi-line edit control for texts above a size | Kept (design.md 8) |
| S7 | Pictures with alpha pasted into two real editors (REQ-217 and REQ-221 fix what is read and stored) | By hand | Add or change the written formats | The owner's step, not run (design.md 11) |
| S8 | The listener after a real lock, sleep and remote-desktop reconnect | Run, lock and unlock, switch user and back, sleep and wake, remote desktop disconnect and reconnect from a second machine; copy after each; once with re-registration and once without | Keep re-registration; add the catch-up read on every session and power message | The owner's trial, not run; logger and steps in design.md 11 |
| S9 | Whether headless tests can get a private clipboard | A test process creates its own window station and desktop, sets them before creating any window, runs the listener and copies there. Pass: the operator's sequence number is unchanged across the run | Headless tests save the operator's clipboard before each test and put it back after (4.1) | Kept: an unnamed station; helper processes join it explicitly (design.md 9) |

## 2. New dependencies

**No new crate and no version change.** `Cargo.lock` gains only the four new workspace members. The Windows calls
come from `windows` 0.101.0, already locked, with more features on the crates that use them:

| Crate | Version | Licence | Change | Purpose | Brings in | Needed by |
| --- | --- | --- | --- | --- | --- | --- |
| `windows` | 0.101.0 (unchanged) | MIT OR Apache-2.0 | features `Win32_System_DataExchange`, `Win32_System_Memory`, `Win32_System_Ole`, `Win32_System_RemoteDesktop`, `Win32_System_Power`, `Win32_System_Time`; on `ft-clip-win` also `Win32_Graphics_Gdi`, already enabled on `ft-launcher-win` | clipboard calls and listener; `CreateBitmap` for the delayed image (S1); global memory; clipboard format ids; session notifications; resume; local time for the row's time | nothing: the features gate modules of the same crate | REQ-201, REQ-281, WIN-209, REQ-259 |
| `windows` | 0.101.0 (unchanged) | MIT OR Apache-2.0 | test only, in `ft-clip-win`'s test feature: `Win32_System_StationsAndDesktops` | the private window station of the headless tests (S9) | nothing | 4.1 |
| `serde`, `serde_json` | 1.0.229, 1.0.154 (unchanged) | MIT OR Apache-2.0 | used by `ft-clip-core` too | `clipboard.json` | nothing new | REQ-297 |

Gate trial, run in this worktree on `9161971`: `cargo add --offline -p ft-launcher-win windows@0.101 --features` with
all seven features, then `cargo deny check licenses sources bans`. Result line: `bans ok, licenses ok, sources ok`.
`Cargo.lock` did not change (`git diff --stat` listed the one manifest only). The manifest was restored with
`git checkout`; the clean tree gives the same result line.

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

## 3. Spec questions and where final 2 and final 3 answer them

Ten behaviours the plan needed were not determined by final 1. Final 2 of `specs/02-clipboard.md` settles all ten.
Five more, met while building on final 2 (questions 11 to 15), are settled by final 3. The plan follows its text.

| # | Question | Answered by (final 2 unless marked) |
| --- | --- | --- |
| 1 | Is a picture offered only in a registered format such as `PNG` a bitmap picture? | REQ-217 (only `CF_BITMAP`, `CF_DIB`, `CF_DIBV5` count); CK-18 |
| 2 | Is the fourth byte of a 32-bit bitmap whose header declares no alpha channel part of the picture? | REQ-221, REQ-223 (padding; opaque; not compared); CD-14, CP-09 |
| 3 | What catalog does the launcher hold while PERF-208 is measured? | PERF-208 (01's section 3.1 benchmark condition, 2,000 entries, for every measurement) |
| 4 | Does an expired item come back when the clock is set back? | REQ-234 (irreversible from the first view that hid it); CL-10 |
| 5 | What kind has a path whose kind cannot be read within the deadline? | REQ-216 (unknown, never treated as a folder) |
| 6 | What is the name of a path with no last segment? | REQ-262, REQ-267 (the whole root in normal form); CQ-32 |
| 7 | How is an unpaired surrogate shown and searched? | REQ-220 (U+FFFD in summary, preview, search name and Q; kept as is otherwise); CQ-33 |
| 8 | Are two missing paths that differ only in case the same path? | REQ-223 (the same, also for separators); CD-13 |
| 9 | In what order do removals run when several rules apply at once? | REQ-232, REQ-237 (expired, image total, item count); CG-19 |
| 10 | What happens when a take emptied the clipboard and then failed to write? | REQ-286 (clipboard empty, no paste, notice, item unchanged, not a copy); CP-17 |
| 11 | Is a standard bitmap whose width or height is 0 an image item? | Final 3: REQ-217, REQ-240 (no: it is no bitmap; no item, no placeholder, the rest of the content decides); CK-19, CK-20 |
| 12 | Does a non-zero alpha mask declare alpha when the compression is `BI_RGB`? | Final 3: REQ-221 (yes: 32 bits, `BI_RGB` or `BI_BITFIELDS` alike, an alpha mask field of a V4 or V5 header that is not 0; nothing else declares alpha); CD-15 |
| 13 | What happens when a text item's saved content is found unreadable only after start? | Final 3: REQ-243, REQ-247, REQ-235, REQ-286 (listed until found; found at preview or take: clipboard untouched, no paste, window stays, notice, the item removed from either zone as a delete removes it); CI-09, CI-10 |
| 14 | Which characters are line breaks in a summary, and does that change the search? | Final 3: REQ-260, REQ-267 (CR, LF, U+000B, U+000C, U+0085, U+2028, U+2029 shown as spaces; the search name joins only CR and LF runs); CQ-34 |
| 15 | Does data unreadable at start and left on disk count in the disk readout? | Final 3: REQ-298, REQ-247 (no: the readout counts the current history only, its items with their image caches); CR-08 |

Raised by the plans, but already decided by the spec; the plan makes the stated choice:

| Question | Deciding clause | Choice in this plan |
| --- | --- | --- |
| Formats offered on an image take | REQ-281 and REQ-221 ask for a bitmap "常见程序" can paste; which formats is implementation-defined | `CF_BITMAP` by delayed rendering (S1, design.md section 3); the system synthesises `CF_DIB` and `CF_DIBV5` for readers; S7 and CP-08, CP-09 check real editors |
| Equal hotkeys | REQ-249 forbids equal bindings; how the invalid edit is handled is implementation-defined | the later change is refused with a notice; the earlier value stays |
| Duplicate paths in one list | REQ-216 records every path and its order; REQ-242 counts paths; REQ-223 uses a set only for equality | all kept in order and counted |
| Network paths | REQ-215, REQ-216, REQ-245 | a path on a share is a disk path; a lost share makes it a failed path, not a virtual file; a share that does not answer within the declared deadline gives the kind unknown (REQ-216) |
| Screen when the history window replaces the input window, foreground-window mode | REQ-257, WIN-201, 01 REQ-10 | the screen of the foreground window just before the summon (during a switch, the input window); REQ-287's origin governs focus and paste only |

Boundaries read as determined, with the clause that decides them: an oversized content never falls back to another
type and never refreshes an equal item (REQ-214, stages 3 before 4); a re-copied existing image is a refresh even in
the over-limit state, since REQ-241 belongs to stage 6 of REQ-214; a paste that ends in REQ-282 is a successful take
(REQ-286 lists the unsuccessful ones); `CanIncludeInClipboardHistory` that is not a 4-byte 0 or 1 excludes (REQ-211).

Implementation-defined choices made here, not gaps: the default hotkey, the keys of 1.6, the pin limit of 100, the
file-list default of 100, the setting ranges, the deadlines (read 800 ms, write 500 ms, existence check of a file
list 500 ms off the clipboard thread, which is REQ-216's deadline for telling a file from a folder, delete 2 s,
clear 10 s, expiry 60 s, REQ-234's declared time), the window size, source shown by name, `disk_bytes` as the
lengths of the current items' content-bearing records and blob files (final 3's REQ-298 counts the current history
only; the log's head and bookkeeping records are no item's), and the method CP-17 asks the implementation notes to
give for making a write fail after the clipboard was emptied (the fault switch of 4.1).

## 4. Tests and acceptance

### 4.1 Vectors by layer

**C** core unit test, no operating system (`crates/ft-clip-core/tests/vectors.rs`, tables parsed from the spec text
with `include_str!`). **H** headless Windows (`crates/ft-clip-win/tests/`): the real clipboard through a test window,
real files, the real engine and store, no application window. **D** desktop (`tests/desktop.rs`): the real binary,
injected input, real editors and the file manager, the state file. **M** manual, steps in the report.

**Rule: a vector is proven at the layer where its observable is real.** The history's contents and order after real
copies, real files or a restart: H. Anything the window shows (rows, preview, dialog), focus, keys, the input method,
or what another program receives (an editor's text, a folder's files): D. The CQ filter is the core matcher's answer
over stated names, which the window only draws: C, with D smoke. Expiry runs on H with a clock-offset file, the one
input not taken from the real system, since an automated run must not move the operator's clock. M only where no
automated layer reaches. Separately, **C holds a test of the pure logic of every vector**, one per id (189, count
checked against the spec): the classification of a format list, the zone order after an operation sequence, the take
outcome, the session's answer to a key, the geometry. Those C tests are a floor, not the proof counted here.

| Group | C | H | D | M |
| --- | --- | --- | --- | --- |
| CK-01 to CK-20 | | 01, 03 to 16, 18 to 20 | 02, 17 | |
| CS-01 to CS-10 | | all | | |
| CD-01 to CD-15 | | 01 to 13 | | 14, 15 |
| CL-01 to CL-10 | | all (05 to 10 with the clock offset) | | |
| CG-01 to CG-19 | | 03 to 19 | 01, 02 | |
| CI-01 to CI-10 | | | all | |
| CQ-01 to CQ-34 | 01 to 32 | | 33, 34 | |
| CW-01 to CW-11 | | | all | |
| CN-01 to CN-08 | | | all | |
| CP-01 to CP-17 | | | 01 to 04, 06, 07, 10 to 17 | 05, 08, 09 |
| CT-01 to CT-11 | | 11 | 01 to 10 | |
| CR-01 to CR-08 | | 02 to 05, 07, 08 | 01, 06 | |
| CM-01 to CM-05 | | | 01, 02, 03, 05 | 04 |
| D-01 to D-11, history window | | | 01 to 06, 08 | 07, 09, 10, 11 |
| **Count (189)** | **32** | **75** | **72** | **10** |

The D rows that carry the judgement: CK-02 pastes into a rich edit control that applies no style and reads back plain
`标题` with no bold run and no link; CG-01 scrolls the preview to the end, checks the last line, pastes into the editor
probe and compares all 1,048,576 characters, and CG-02 pastes the refused text the same way; CT-01 to CT-10 run as one
sequence through the real window, the real clear dialog (cancel in CT-07, the check box in CT-10) and a real restart
for CT-03, with the CT-05 residue scan of the data folder; CK-17 and CI-01 read the row and the preview from the
state file; CQ-33 reads the row and preview from the state file and the code units from the clipboard after the
copy-only take; CP-17 drives the take with the fault switch on and checks the editor, the notice and the order. Smoke a
layer up: CQ-20, CQ-26, CQ-27, CQ-31 and CQ-32 on D.

Not reachable by an automated layer:

| Vector | Reason | Automated part |
| --- | --- | --- |
| CP-05 | the origin must run elevated, which needs the consent prompt | the paste path with an origin that ignores input (D) |
| CP-08, CP-09, CD-14, CD-15 | the observable is a real image editor's picture; a probe that reads the clipboard like an editor could pass where an editor fails | H reads back every written format pixel-exact, alpha included; for CD-14, one item and alpha 255 throughout; for CD-15, two items and G3's alpha of 128 kept |
| CM-04, D-11 | two monitors with different scaling, and a judgement of sharpness | scaling arithmetic and re-layout on a DPI change (C) |
| D-07, D-09, D-10 | unplugging a monitor, changing scaling, moving the taskbar on the operator's system | the geometry on LAYOUT-1 (C) |

D-02 to D-05, D-08 and CM-01 to CM-03 are desktop tests that need LAYOUT-1. On fewer monitors they skip with a stated
reason; this machine has one, so before the report they are run on a LAYOUT-1 desk, or reported not run with their
manual steps done, as 01 did. Also by hand, although their vectors are automated: what the file manager and a mail
program really put on the clipboard (CK-08, CK-12, CK-14 are fed by a test window).

**Isolation.** H tests run in a private window station and desktop (S9, passed): the test process creates them
unnamed (a named station is refused to a standard user) and sets them before creating any window, and every helper
process joins them explicitly, since children do not inherit them. The test run never touches the operator's
clipboard; the check is the operator's sequence number, unchanged across the run (design.md section 9). D tests
drive the real desktop, so they always save and restore.

Test means added, all behind the `desktop-tests` feature: the state file gains mode, filter, rows, marks, highlight,
preview descriptor, status line and readouts; the clock-offset file; `ft-probe` gains modes to copy text, a bitmap, a
file list or any named format with given bytes, to hold the clipboard open for a time, to race a write against the
program's close (S3), and a multi-line editor and a rich edit control; a fault switch that fails one
`SetClipboardData` after `EmptyClipboard`, the method CP-17 asks the implementation notes to give (REQ-286).

### 4.2 Performance

Machine, build and method as the 01 report: release binary without test features, read from outside the process,
32 samples, nearest-rank p95. The benchmark history is made by a harness tool that calls the store's writer
(`ft-clip-win` as a library) into a temporary data folder: 1,600 texts (lengths spread from 1 to 2,000 characters, a
quarter at 2,000 Han characters, a tenth at 2,000 characters outside the basic plane), 300 file items of 1 to 5 paths
in a temporary tree, from a fixed seed. Pictures are generated distinct 1920 × 1080 images; for PERF-208 they enter by
real copies. One H test checks that a store filled by real copies holds the same records. Each row's baseline is
measured first, on the same build, with an empty history.

| Id | Metric | Probe | Fails when |
| --- | --- | --- | --- |
| PERF-201 | hotkey key-down to the surface in front with the input focused, and to the first screen frame equal to the final one | as PERF-01 (launcher baseline: 12.64 and 46.52 ms p95, measured) | p95 of either > 100 ms |
| PERF-202 | one character, or one filter step, to the first frame equal to the settled one | as PERF-02, 36 characters and 4 filter steps | p95 > 100 ms |
| PERF-203 | arrow key to the preview frame | frame capture of the preview pane; text items and image items apart | text p95 > 100 ms; image first frame p95 > 100 ms or sharp frame p95 > 1 s |
| PERF-204 | Enter to the surface not visible; Enter to the text in the editor probe | `IsWindowVisible`; the probe's text; a text item of 2,000 characters | hide p95 > 100 ms, or text p95 > 1 s, or any sample without the text |
| PERF-205 | a copy by the probe to the row on screen, window shown | frame capture and the probe's timestamp | p95 > 1 s |
| PERF-206 | idle processor use, declared as in 01: at most 0.1 % of one logical processor over 600 s, from 60 s after the last hide, `GetProcessTimes` | the harness checks the clipboard sequence number did not move during the window (launcher baseline 0.0078 %, measured) | average > 0.1 % |
| PERF-207 | 20 distinct short texts 0.1 s apart, 32 rounds | the first 20 rows after each round | any round with a text missing or out of order |
| PERF-208 | `PrivateUsage`, with the working set reported beside every sample. Launcher warm first: its PERF-07 sequence on 01's section 3.1 benchmark catalog of 2,000 entries, as in the 01 measurement report, held for every sample (PERF-208). Then the 100 pictures copied through the real clipboard by the probe; samples: hidden before the first summon; every 50 ms from each image copy until 1 s after its record is stored; the same from Enter on an image take until 1 s after the window hides; every 50 ms for 5 s after a hide from the history mode (design.md section 10 leaves it open); hidden settled after the whole sequence; shown maximum. Then 29 more pictures by real copies and the same samples at 129. The probe build's renderer diagnostic (S2) runs once at each size | `GetProcessMemoryInfo` from outside; the memory probe for the breakdown | any hidden sample taken 1 s or more after a capture or take > 30 MB; settled hidden > 30 MB at 100 or at 129; hidden(129) − hidden(100) ≥ 8,294,400 bytes; shown > 80 MB; more than one rasteriser block |
| PERF-209 | (a) time the clipboard is held per read and per write; (b) 200 copy-then-paste cycles of a second process, with and without this program | (a) durations logged in test builds; (b) the second process's failures and open latency | (a) p95 > 10 ms for benchmark text or > 50 ms for a benchmark picture; (b) any failure, or p95 latency more than 5 ms above the baseline |
| PERF-210 | PERF-201 and PERF-202 at 10,000 items (the benchmark mix times five, 129 pictures); UI liveness during a search | as above; `SendMessageTimeout` probes | declared: PERF-201 p95 > 100 ms; PERF-202 p95 > 300 ms; any probe answered after 100 ms |

The 10 ms and 50 ms of PERF-209 and the 300 ms of PERF-210 are declared here before measurement, as 01 did for
PERF-06; a change needs a measurement that forces it.

### 4.3 Windows constraints

| Id | Check |
| --- | --- |
| WIN-201 | C: `place` with the history `SurfaceSpec` on LAYOUT-1 for D-01 to D-06 and D-08, and both specs on equal inputs give the same monitor and each its own centre (CM-01 to CM-03). D: D-01, D-06 here; the LAYOUT-1 tests on a LAYOUT-1 desk |
| WIN-202 | C: thumbnail and preview sizes for 100 % to 250 %, no upscaling. M: CM-04 |
| WIN-203 | C: layout on work areas narrower and shorter than the default. D: CM-05 with the work area narrowed by a test switch; the window still lists, searches and takes |
| WIN-204 | C: a refusing `SummonGate` stops the history summon and nothing else. M: a full-screen program in front |
| WIN-205 | The binary carries no elevation request (checked like the segment-heap manifest test). M: CP-05 |
| WIN-206 | C: CP-13's texts through the store and back. H: a file list with a non-ASCII path and one longer than 260 characters, captured and taken. D: CP-13 |
| WIN-207 | The existing palette is used; D: the history mode drawn under the three palettes by a test switch, text and background colours differ. M: a look in high contrast |
| WIN-208 | H: after a take the clipboard holds only the item's formats and those the system adds, none of the history-control formats, and no private format. A test searches the sources for any use of the system clipboard-history interface and fails on one |
| WIN-209 | H: the re-registration path driven by posted session and power messages, no double capture. M: S8's trial repeated on the release build (lock, switch user, remote desktop disconnect and reconnect, sleep); a copy after each is captured |

### 4.4 Phases

| Phase | Work | Ends in a check that can fail | Must pass before the next |
| --- | --- | --- | --- |
| 0 | Spikes S1 to S6 and S9; S7 and S8 left as the owner's steps. Done: `docs/02-clipboard/design.md` | Each spike has a number against its line in 1.7 or 1.8; S2's renderer diagnostic passes; the hidden total with measured values is at most 28 MB (the owner's gate) | Met: 24.05 MB hidden; no rasteriser block 4.5 s after a history hide with the fallback; delayed rendering adopted and re-measured |
| 1 | `ft-common` and `ft-win-common` by moving files; `SurfaceSpec` (running now; `surface.rs` is not part of it) | Every 01 test passes unchanged; the 01 performance run in quick mode is within noise; `cargo deny`; the lock file differs by workspace members only | all of it |
| 2 | `ft-clip-core`: model, pipeline, dedupe, limits, expiry, take rules, settings, readouts | The pure tests of every CK, CS, CD, CL, CG, CT and CR vector; a count test that every id has one | all C tests of the phase |
| 3 | Store: record codec (pure), log and blob files, intents, recovery, sweep, compaction, bitmap reader and writer | C: codec round trips, torn and damaged records. H: a kill between every two durable steps of a capture, a file refresh, a delete, a clear of 1,000 items and an eviction during an add, each followed by a restart; a write that fails (REQ-246); a damaged log (REQ-247) | after every restart: the surviving order and paths equal the expected, readouts match, no killed text or pixels are findable in the folder |
| 4 | Clipboard thread and engine thread | H: the H rows of 4.1; S3's racing-writer test as a regression; the `Emptied` fault test (the clipboard holds no format afterwards, no item is added or changed, no paste is sent); the WIN-208 and WIN-209 checks | CS-01, CS-07 and CS-09 scans; CR-05 in 32 of 32 rounds; the operator's sequence number unchanged by the H run |
| 5 | Search (reference, fast, differential) and the history session | C: CQ-01 to CQ-31, the pure tests of CN, CW, CM and D; the differential test; a cost test in the style of 01's `cost.rs` | zero differences; S4's bound met in a release bench |
| 6 | The surface: `surface.rs` with its tests, history mode, drawing, preview, menus, clear dialog, take and paste, hotkey; delivered in three pull requests (section 5, rows 6a to 6c) | D: the D rows of 4.1; every 01 desktop test still passes | all D tests three runs in a row, for each of the three pull requests |
| 7 | Measurement and report | PERF-201 to PERF-210 as in 4.2; the manual checks and S8's trial; `docs/02-clipboard/report.md` | every row of 4.2 |

Phase 0 is done (design.md); phase 1 runs now. Final 2 of `specs/02-clipboard.md` is on `main` (`3ad72a7`); phase
2 and every later phase start only after the branch is synced with it, so they build on its text.
Phases 3 and 5 depend only on phase 2 and can run side by side. Phase 3 is delivered in two pull requests, its pure
half and then its Windows half (section 5, rows 3 and 5a), and phase 4 starts only after the second is merged.
Phase 6 is delivered in three pull requests, each started only after the one before it is merged (section 5, rows 6a
to 6c): first the surface state machine with the launcher driven through it and nothing a user can see changed, so
that a regression of 01 can only come from that step; then the history mode shown; then its actions.
A spec gap found later is handled as `AGENTS.md` requires and listed at the end of its task.

## 5. Delivery sequence

Every pull request states its lock-file changes; none adds a registry crate. `Cargo.toml` and `Cargo.lock` are
code-owned, so each of these needs the owner's review for the manifest lines alone.

| # | Title | Contains | Depends on | May touch |
| --- | --- | --- | --- | --- |
| 0 | `docs(02-clipboard): spike results and design` | S1 to S6 and S9 numbers, the S7 and S8 steps for the owner, the budget table with measured values. No code: the spikes are thrown away; pull request 12 | the owner's go-ahead (given) | `docs/02-clipboard/` |
| (spec) | `specs/02-clipboard.md` final 2, merged as `3ad72a7` | the answers named in section 3 | — | `specs/` |
| 1 | `refactor(common): move matching, path keys and placement to ft-common` | file moves, re-exports, `SurfaceSpec`; `ft-win-common` with `util.rs` and the file helpers. Not `surface.rs`, which lands with pull request 6a | 0 may run beside it | `crates/ft-common/`, `crates/ft-win-common/`, `crates/ft-launcher-core/{Cargo.toml,src/}`, `crates/ft-launcher-win/{Cargo.toml,src/lib.rs,src/util.rs,src/storage.rs}`, `Cargo.toml` (members), `Cargo.lock` |
| 2 | `feat(clip-core): history model and capture rules` | phase 2 | 1; the branch synced with final 2 on `main` | `crates/ft-clip-core/`, `Cargo.toml` (members), `Cargo.lock` |
| 3 | `feat(clip-core): store records and bitmap reader` | the pure half of phase 3 | 2 | `crates/ft-clip-core/` |
| 4 | `feat(clip-core): search and the history session` | phase 5 | 2 | `crates/ft-clip-core/`, `crates/ft-common/` (the `flat` function made public) |
| 5a | `feat(clip-win): the store on real files` | the Windows half of phase 3: the new crate `ft-clip-win` with the store on `history.log` and `blobs\` (the durable steps with their flushes, the cut back after a failed append, recovery at start, the random sync mark, the set-aside of an unreadable log, checked reads of text and pixel blobs, thumbnails, compaction, `disk_bytes`), and phase 3's H checks on real files in a folder the tests make. Nothing that reads or writes the clipboard, no window | 3 | `crates/ft-clip-win/`, `crates/ft-clip-core/src/history.rs` (the `Store` seam only), `Cargo.toml` (members), `Cargo.lock`, `docs/02-clipboard/plan.md` (this row) |
| 5b | `feat(clip-win): clipboard thread and engine` | phase 4, the H kit with its window station | 5a merged | `crates/ft-clip-win/`, `Cargo.lock`, `src/bin/ft-probe.rs` |
| 6a | `refactor(app): the surface state machine` | the first part of phase 6, with nothing a user can see changed: `surface.rs` (state `Hidden`, `Launcher` or `History`, the origin window, the one-step switch; both modes modelled, only `Launcher` reachable) with a test per transition and per rule of 1.6's rows "Never both shown" and "Origin window" and generated sequences from a fixed seed; the launcher's `app.rs` driven through it in place of its own shown state and previous window, with the same focus, placement, timings, hides and notices; the launcher's `SurfaceSpec` moved to `ft-common`, re-exported under its old path and used by CM-01's core test. Not in it: a second hotkey, a reachable history mode, any drawing or layout of the history, a dependency of a launcher crate on `ft-clip-win`, a new desktop vector of 02. Gate: every 01 test unchanged, the desktop suite 32 of 32 three runs in a row, the 01 performance harness in quick mode on `main` and on the head (timings within noise, PERF-07 hidden against 01's 22.9 MB) | 4, 5b | `crates/ft-common/src/{lib.rs,placement.rs,surface.rs}`, `crates/ft-common/tests/`, `crates/ft-launcher-core/src/{lib.rs,placement.rs}`, `crates/ft-launcher-win/src/app.rs`, `crates/ft-clip-core/tests/window_vectors.rs`, `docs/02-clipboard/plan.md` (this row and 4.4) |
| 6b | `feat(app): the history mode shown` | the second hotkey (REQ-248, REQ-249); summon and hide (REQ-250 to REQ-255); the list, search, filter and preview; placement (REQ-257, WIN-201 to WIN-203); the release of the target and the factory at a hide from the history mode (1.6, PERF-208; a departure from S2's 1 × 1 frame, design.md section 4 addendum); CW-07 | 6a | `crates/ft-common/src/surface.rs`, `crates/ft-launcher-win/{Cargo.toml,src/app.rs,src/render.rs,src/lib.rs}`, `crates/ft-clip-win/`, `Cargo.toml` (root package dependencies), `Cargo.lock`, `src/main.rs`, `src/bin/ft-probe.rs`, `tests/desktop.rs`, `tests/desktop/kit.rs` |
| 6c | `feat(app): the history mode's actions` | take and paste (REQ-278 to REQ-287); pin and unpin, delete, the clear dialog (REQ-288 to REQ-295); the item and window menus; notices; damaged items (REQ-243, REQ-245); CI-09 and CI-10 | 6b | `crates/ft-launcher-win/{src/app.rs,src/render.rs,src/dialogs.rs,src/lib.rs}`, `crates/ft-clip-win/`, `Cargo.lock`, `src/bin/ft-probe.rs`, `tests/desktop.rs`, `tests/desktop/kit.rs` |
| 7 | `test(clip): measurements and report` | phase 7 | 6c | `tests/perf.rs`, `docs/02-clipboard/` |

Pull requests 3 and 4 are independent of each other; 5a depends on 3 alone, and 5b starts only once 5a is merged (the
owner's decision of 2026-12-05, which split the earlier row 5 in two). Phase 6 is three pull requests, 6a, 6b and 6c,
each started once the one before it is merged (the owner's decision of 2026-12-06, which split the earlier row 6 in
three); the desktop suite three runs in a row is part of the gate of each. None touches `.github/`, `.cargo/`,
`deny.toml`, `rust-toolchain*` or `specs/`.

## 6. Rationale

**Store format.**

| Alternative | Why not |
| --- | --- |
| One JSON file rewritten on every change, as the launcher stores user data | A copy would rewrite the whole index (about 0.6 MB at the benchmark size, far more with inline text), ten times a second under PERF-207; a crash loses whatever the writer had not reached |
| One file per item, text included | 2,000 opens to load at start and 1,600 to build the search text at a summon; the time depends on the file system and its filters and cannot be bounded from here |
| An embedded database | A new crate with compiled C code and a licence to clear; deletion would need a vacuum to take content off the disk (REQ-290) |
| Append-only log with tombstones | Deleted text would stay in the file until a compaction, so every delete would force one |
| **Chosen: a record log with in-place kill, intents before removals, blobs for large bodies** | One sequential read loads it; a change is one small append; a delete zeroes the content at once; damage is confined to a record (REQ-247); a removal interrupted by a crash is found and finished from the log alone |

**Image cache.**

| Alternative | Why not |
| --- | --- |
| Lossless compression through the system imaging component | Smaller on disk, but every dedupe confirmation, validity check and take would decode; a 64 MB picture would take longer than the hide budget allows; the codec enters the identity path |
| Pixels kept in memory | 7.91 MB per benchmark picture against a hidden margin of 3.95 MB under the owner's 28 MB (design.md section 10) |
| Hash only, no pixel compare | Exact identity (REQ-223) would rest on a hash |
| **Chosen, and decided by the owner: raw BGRA with a checksum, plus a small thumbnail file** | Exact, streamed with a row buffer, validity is one pass, disk use is bounded by the user's image total limit and reported (REQ-298) |

**Where the index lives while hidden.**

| Alternative | Why not |
| --- | --- |
| Everything in memory, bodies included | Up to 12.21 MB of text at the benchmark size (1,600 × 2,000 × 4 bytes), unbounded beyond it |
| Nothing in memory, the log read at every capture and summon | Every copy would read the log to dedupe; PERF-201 would depend on the disk |
| A memory-mapped store | Mapped pages are outside `PrivateUsage`, so the budget would be met by the choice of metric; the working set would still hold the store, and compaction under a mapping is fragile |
| The launcher's full name index for every text | 171 MB (computed, 1.5) |
| **Chosen: metadata, hash and a short summary per item in memory; bodies on disk; search text built at summon and dropped at hide** | 0.75 MB at the benchmark size, about 3.9 MB at the largest setting (computed: 10,000 × 336 bytes plus maps), and the 129-image test adds kilobytes |

**Window sharing.**

| Alternative | Why not |
| --- | --- |
| A second top-level window with its own render target | "Never both shown" becomes a rule to enforce across two windows' activation messages; the launcher's rasterizer keeps a 6.2 MB block once it has drawn (measured, report 2a), and whether a second target brings a second block is unknown, which alone could use the whole margin; two edit controls, two input-method contexts |
| A second window drawn with plain GDI | A second drawing stack for text, marks and scaling, against WIN-201's "all of WIN-01 to WIN-09" |
| A separate process for the history | PERF-208 counts the whole program, and two processes pay the runtime twice |
| **Chosen, and decided by the owner: one window with two modes** | The invariant of REQ-255 holds by construction; origin tracking (REQ-287) is one field; one target and one edit control; 03's entry from the input window is a mode switch. Cost: `app.rs` is changed, guarded by the 01 desktop tests, and the larger target keeps its rasteriser's scratch until the hide of 1.6 lets the factory go (S2, design.md section 4 and its 6b addendum) |

**Other decisions.** Sequence numbers over a marker format for own writes: a marker would be visible to other
programs (WIN-208) and absent after another program rewrites the clipboard. A separate clipboard thread over the UI
thread: a read can wait on the source application. Disk before memory on every change: REQ-246 and REQ-290 then hold
without a recovery path for additions, and removals recover from their intent. A fast search path checked against
the reference path, over a second matcher: the rules stay in one place (REQ-266).

## 7. Synthesis

**Base:** plan P2, this document's design, scored 25 of 30 by an independent judge against 20 and 21; the judge and
the lead agreed on it. One rendering surface answers the largest measured retained allocation, one engine owns the
store and the history, identity is exact, the capture constructor keeps sensitive content out by construction, and
search keeps one matcher behind a differential test, with no new crate. The owner has since made the window, image
format, phase 0 gate and delayed-rendering decisions final, and final 2 of the spec answers the ten questions of
section 3.

Carried over, with source:
- From P1: own writes told apart by the sequence number, tested against a writer racing the close (1.4, S3; S3
  moved the read to right after the close and added the owner check); the order of removals when several rules
  apply at once (question 9, now REQ-232 and REQ-237); real-editor and large-text desktop checks (CK-02, CG-01 on D).
- From P3: the renderer diagnostic with a failing threshold (S2, PERF-208); the private window station for headless
  tests, save and restore only as fallback (S9, 4.1); the real lock, sleep and reconnect trial (S8); releasing held
  modifiers before the paste (1.6); the launcher's catalog during PERF-208 (question 3).
- From the judge: durable intents and file-refresh records (1.3); one unit, 4-byte worst-case characters, caches at
  their caps, both S1 branches until S1 settled them (1.7); every vector placed where its observable is real (4.1);
  PERF-208 sampled within 1 s of capture and take, with working set (4.2); a take that empties the clipboard and then
  fails (question 10).

Rejected: two windows (a possible second 6.2 MB rasteriser block, priced by P3 at 31.6 MB hidden, and REQ-255 enforced
across two windows instead of by construction); PNG through the system codec (a decode in every dedupe, validity
check and take, and the codec in the identity path); digest-only identity (REQ-223 asks for exact equality, and a low
collision chance is a risk estimate); memory-mapped text packs (the budget met through the choice of metric, the
working set still holding them, fallback heap reads charged); leaving 15 vectors to manual checks (P1; nine remain
manual here, each with its reason in 4.1).
