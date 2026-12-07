# 02-clipboard: spike results

This document holds the results of phase 0 of `docs/02-clipboard/plan.md`. Phase 0 is the throw-away prototypes of
the plan's section 1.8, S1 to S9, measured before any module code is written. For each prototype it gives the
question, the method, the raw values, the result against the plan's line, and the decision: the plan's line kept, or
a fallback adopted and measured again. Section 10 repeats the plan's hidden-memory table (1.7) with measured values.
Section 11 lists what was not run and the steps left for the owner.

Prototype ids are the plan's: S8 is the owner's lock, sleep and remote-desktop trial, and S9 is the private window
station. Requirements are named by the ids `specs/02-clipboard.md` gives them.

The prototypes were written outside the repository, in `C:/dev/ft-spikes-02/`, and are not committed. They use only
crates and versions in this repository's `Cargo.lock`; their lock file differs from the repository's only in the
name of the root package. The S2 prototype is a patch to the launcher in a detached worktree of this branch, built
into its own target folder; the worktree is removed at the end. Raw outputs are in `C:/dev/ft-spikes-02/raw/`, and
each section names its files.

## 1. Setup

| Item | Value |
| --- | --- |
| Machine | Intel Core i7-12700K (20 logical processors), 31.8 GB, NVIDIA GeForce RTX 5070 Ti and Intel UHD 770, Windows 11 Pro 10.0.26200, 150 % scale (144 DPI); the machine of the 01 report |
| Toolchain and build | rustc 1.100.1, release profile. The S2 runs use two builds of the patched launcher: a plain release build for the numbers, and the `desktop-tests` probe build for the renderer diagnostic, as the 01 report did |
| Memory metric | `PrivateUsage` from `GetProcessMemoryInfo`, read from another process; the working set is in the raw files |
| Catalog for launcher memory runs | The 01 report's benchmark catalog: 2,000 benchmark user items, 2 test user items, and this machine's real sources (StartMenuUser 56 items, StartMenuCommon 80, DesktopUser 29, DesktopCommon 14, PackagedApps 48; 160 catalog entries). Every S2 run loaded it |
| Desktop lock | Every run that injected input, used the interactive clipboard or measured a time held `C:/dev/ft-desktop.lock`, apart from the three runs named in section 12. No stale lock was found |
| Interactive clipboard | Runs that wrote it saved its text first and put it back after (`clip.exe save` and `restore`) |

S1, S3 and S9 run their clipboard work in a private window station (S9) unless a row says "interactive". The private
station gives each run a clipboard of its own. S1 and S3 were also run on the interactive desktop to confirm.

## 2. Summary

| Id | Question | Result | Verdict | Decision |
| --- | --- | --- | --- | --- |
| S1 | Do pixels put on the clipboard stay charged to the writer? | `CF_DIB` from a global block: +7.95 MB stays, 10 of 10. Delayed `CF_DIB`: +0.00 until a reader asks, then +7.95. `CF_BITMAP` from `CreateBitmap`: +0.02, eager or delayed, 10 of 10 | Plan's line fails; owner's fallback fails after a paste | Delayed rendering, rendered as a `CF_BITMAP` made by `CreateBitmap`. Measured again: +0.02 |
| S2 | History-mode residue after hide, and rasteriser blocks | No fallback: 28.1 to 28.7 MB hidden after the history size, one 15.89 MB block; 32.02 MB after a paint series | Plan's line fails | Shrink the target to 1 × 1 and draw one frame at a history hide; scale the preview to the pane before Direct2D. Measured again: residue +0.20 to +0.25 MB; 22.33 to 22.43 MB 1.5 s after a history hide; no block from 4.5 s on |
| S3 | Telling our writes from others by the sequence number | The number registered before `CloseClipboard` is never the one the listener sees: close adds the synthesized formats. Right in 97 of 200 race rounds | Plan's line fails | Read the number right after `CloseClipboard`, before the thread handles any message, and check that the owner is the io window. Both right in 200 of 200 rounds in every race run |
| S4 | Search cost | Fast path 0.3 to 2.2 ms per key, but 17 of 85 keys took 231 to 646 ms: queries longer than the head | Plan's line fails | A head sized to the query. Measured again: worst key 20.85 ms, hit sets equal to the reference path |
| S5 | Focus back, then one paste, with modifiers held | 840 of 840 takes right over the editor probe and a RichEdit window; Enter with Win held is not delivered by the system (0 of 40 takes). Without the neutral key, Win held: 0 of 10 | Pass | Plan's line kept; neutral key 0xE8, required for Win |
| S6 | 1 MB text preview | 2.2 to 4.8 ms to the first frame, +2.3 to +4.95 MB private; laying out a 1,048,576-character line whole takes 99 to 135 ms | Pass | Plan's line kept: lines in view only, a long line in pieces of 4,096 units |
| S7 | Pictures with alpha in two real editors | Not run: by hand | — | Owner's step (section 11) |
| S8 | Listener after lock, sleep, remote desktop | Not run: the owner's trial | — | Owner's steps and logger (section 11) |
| S9 | A private clipboard for headless tests | Interactive sequence number unchanged in 3 of 3 runs; 20 of 20 copies seen in order inside | Pass | Plan's line kept |

## 3. S1: pixels on the clipboard

**Question.** Whether pixels handed to `SetClipboardData` stay charged to this process after the clipboard is closed.
The owner's rule: if the hidden total would exceed 28 MB, adopt delayed rendering of images and measure again.

**Method.** `s1.exe <mode> 10`. Each run starts a fresh child, which writes one 1920 × 1080 32-bit picture (8,294,400
bytes of pixels, 7.91 MB). The parent reads the child's private bytes from outside at four points:
- idle, before the write;
- 1 s after the child closes the clipboard;
- 1 s after another process read `CF_DIB`, which forces a delayed render;
- 1 s after a third process replaced the clipboard with text.

The reader also compares every pixel with what was written. Modes:
- `eager`: `CF_DIB` in a `GlobalAlloc` block;
- `delayed`: `CF_DIB` rendered on `WM_RENDERFORMAT`;
- `bitmap`: `CF_BITMAP` from `CreateBitmap`, a device-dependent bitmap;
- `delayed-bitmap`: `CF_BITMAP` rendered on request;
- `bitmap-compat`: `CreateCompatibleBitmap` and `SetDIBits`;
- `dibsection`: `CreateDIBSection`.

**Raw values** (private after the event minus idle, MB; 10 runs unless stated; idle 1.16 to 1.20 MB):

| Mode | After close | After a reader | After another program replaced it | File |
| --- | --- | --- | --- | --- |
| `eager` | 7.95 (10 of 10) | 7.95 | 0.02 | `s1-eager-private.txt` |
| `delayed` | 0.00 | 7.94 to 7.95 | 0.01 to 0.02 | `s1-delayed-private.txt` |
| `bitmap` | 0.01 to 0.03 | 0.01 to 0.02 | 0.01 to 0.02 | `s1-bitmap-private.txt` |
| `delayed-bitmap` | 0.02 to 0.03 | 0.01 to 0.03 | 0.01 to 0.03 | `s1-delayed-bitmap-private.txt` |
| `bitmap-compat` (5 runs) | 0.02 | 0.01 to 0.02 | 0.01 to 0.02 | `s1-bitmap-compat-private.txt` |
| `dibsection` (5 runs) | 7.94 to 7.95 | 7.93 to 7.94, and the reader got 0 bytes | 7.93 to 7.94 | `s1-dibsection-private.txt` |
| `eager`, interactive desktop (3 runs) | 7.95 | 7.95 | 0.02 | `s1-eager-interactive.txt` |
| `bitmap`, interactive (3 runs) | 0.02 to 0.03 | 0.02 to 0.03 | 0.02 to 0.03 | `s1-bitmap-interactive.txt` |
| `delayed-bitmap`, interactive (3 runs) | 0.02 | 0.02 | 0.02 | `s1-delayed-bitmap-interactive.txt` |

Other observations:
- The `eager` block's handle still reports `GlobalSize` 8,294,440 after close: the system keeps the writer's block
  and does not copy it.
- From a `CF_BITMAP`, the system gives readers a synthesized `CF_DIB` of 8,294,452 bytes (40-byte header, bit fields,
  bottom-up). Its pixels equal those written in all 2,073,600 positions, in B, G, R and the fourth byte.
- A second run wrote 256 distinct fourth-byte values (`s1-bitmap-alpha-check.txt`). None was changed: the fourth
  byte survives the device-dependent bitmap.
- The paged-pool quota of the child rose by 0.13 MB.
- A take of a `CF_BITMAP` inside the launcher binary (S2's patch, `FT_S1_TAKE=2`) moved hidden private bytes by +0.00
  MB in 6 runs: rounds 1 and 3 of each arm in section 4, step "1 s after an image take".

**Result.** The plan's line (nothing stays charged) fails for `CF_DIB`: the 7.91 MB stays charged until another
program replaces the clipboard. With 7.95 MB the hidden total would be 31.97 MB (section 10), over the owner's 28 MB.
The owner's fallback, delayed rendering, holds only until something pastes. Every take in `Paste` mode is followed by
a paste, so the pixels would be charged after nearly every image take.

**Decision.** Delayed rendering is adopted, as the owner decided. The render answers `WM_RENDERFORMAT` and
`WM_RENDERALLFORMATS` with `CF_BITMAP` from `CreateBitmap` (32 bits per pixel, the stored BGRA rows), not with a
global `CF_DIB` block. Measured again (`delayed-bitmap`, 13 runs): +0.01 to +0.03 MB in every state. Readers that
ask for `CF_DIB` or `CF_DIBV5` get the system's synthesized copy, with the fourth byte kept. An eager `CF_BITMAP`
measures the same, so delayed rendering is not needed for memory. It is kept because the owner decided it and
because it holds no pixels at all until a reader asks. The `CF_BITMAP` pixels are held by the system outside this
process's private bytes, as with any program's copy. That the pictures paste correctly into real editors is S7's
question and is not settled here. The race of S3 was run again with delayed formats (section 5).

## 4. S2: the history mode's residue

**Question.** Hidden private bytes after the surface was used at the history size, and whether it keeps a second
rasteriser block. The plan's failing line: more than one private allocation of 4 MB or more outside the heaps, or
hidden private bytes more than 1.5 MB above the launcher-only run.

**Method.** The patched launcher draws a history-mode surface on the launcher's renderer: 10 rows of text and a 1920 ×
1080 picture scaled into a preview pane, window 1140 × 720 px. The 01 harness (`tests/perf.rs`, `MEMSTEPS`) gained
these steps, with `FT_S2=history`:
- summon, the history size drawn, hide, then samples at 1.5, 2.5, 4.5, 7.5, 10.5, 15 and 30 s after the hide;
- then the 01 memory steps on the 01 benchmark catalog;
- a sample 6.5 s after "hidden again";
- in round 1, a series of 8 history paints, each a resize to the history size, a paint and a hide, sampled 6 s
  after the last hide;
- an image take and a replacement by another program (S1's check inside the launcher).

Arms:
- launcher only, without the history steps;
- history, no fallback;
- history with a fallback applied at the history-mode hide.

The arms alternate in each round, 3 rounds. The harness's raw files are `s2c-<arm>-<round>.txt`. The history-only runs
`s2b-<build>-<fallback>-<n>.txt` stop 15 or 30 s after the hide.

**Raw values, history-only runs** (private MB: started; drawn; 1.5 s after hide; later samples):

| Fallback at hide | Run 1 | Run 2 |
| --- | --- | --- |
| none | 13.68; 31.21; 29.81; 28.71 from 2.5 s to 15 s; 28.52 at 30 s | 11.73; 30.38; 29.51; 28.41 at 15 s |
| `Resize` to 1 × 1 | 12.06; 30.47; 29.52; 28.43 at 15 s | 13.09; 30.86; 29.70; 28.60 at 15 s |
| release the target | 12.38; 30.46; 29.72; 28.62 at 15 s | 12.87; 30.89; 29.61; 28.51 at 15 s |
| `Resize` to 1 × 1, then one empty frame | 13.46; 31.11; 29.62; 29.07 at 2.5 s; 14.33 from 4.5 s to 15 s; 14.17 at 30 s | 13.28; 30.91; 29.61; 29.06 at 2.5 s; 14.31 from 4.5 s; 14.14 at 30 s |
| `Resize`, then five empty frames | 13.29; 31.05; 29.74; 14.44 at 15 s | 13.07; 30.93; 29.51; 14.21 at 15 s |

Renderer diagnostic, probe build, no fallback (`s2b-probe-none-1.txt`), private allocations of 4 MB or more outside the
heaps:
- after start: none;
- history size drawn: one block of 15.89 MB;
- 1.5 s after the hide: the same block, 15.89 MB;
- 15 s after the hide: the same block, 14.79 MB.

The launcher's own block after a long list is about 6 MB (01 design, spike 2).

**Raw values, full sequence** (private MB):

| Step | Launcher only (rounds 1, 2, 3) | History, no fallback | History, shrink and one frame |
| --- | --- | --- | --- |
| 1.5 s after the history-size hide | — | 29.77, 29.43, 29.75 | 29.34, 29.74, 29.55 |
| 2.5 s after it | — | 28.67, 28.33, 28.65 | 28.79, 29.19, 29.00 |
| 4.5 s after it | — | 28.67, 28.33, 28.65 | 14.05, 14.44, 14.25 |
| 30 s after it | — | 28.49, 28.13, 28.49 | 13.84, 14.23, 14.10 |
| Hidden again (1.5 s after the 01 sequence's last hide) | 22.91, 22.73, 22.93 | 23.23, 22.90, 23.04 | 23.14, 22.98, 23.13 |
| 6.5 s after that hide | 18.91, 18.72, 18.93 | 19.23, 18.90, 19.03 | 19.13, 18.97, 19.12 |
| 6 s after a series of 8 history paints (round 1) | — | 32.02 | 18.07 |
| 1 s after an image take (`CF_BITMAP` in rounds 1 and 3, `CF_DIB` in round 2) | +0.00, +7.93, +0.00 | +0.00, +7.93, +0.00 | +0.00, +7.93, +0.00 |

The 01 sequence's launcher-size frames shrink the rasteriser's block again. Without the fallback, the "hidden again"
step is therefore only 0.1 to 0.3 MB above launcher only. The block stays large when the history mode is the last one
drawn, as after the paint series (32.02 MB). In every arm, private bytes fall by 4.0 MB between 1.5 s and 6.5 s after a
hide. The launcher has the same drop, so the 01 report's 22.60 MB was sampled before it.

History resize and first paint after a hide, round trip of `SendMessage`, 8 runs:
- no fallback: 7.64 to 11.51 ms;
- with the fallback: 8.69 to 12.87 ms.

**Result.** The plan's line fails. With no fallback the residue after a history hide is 13.11 MB in the full sequence
(32.02 against 18.91 launcher-only at the same point) and about 14 MB in the history-only runs (28.13 to 28.71
against 14.05 to 14.44 with the fallback). There is one block, so the block count passes; the 1.5 MB residue fails.
Shrinking alone and releasing the target did not help (28.43 to 28.62 MB at 15 s). The memory is given back only when
the target has drawn a frame at a small size. It then goes back between 2.5 s and 4.5 s after the hide, in every run,
whether one or five frames were drawn.

**Decision.** At a hide from the history mode, resize the target to 1 × 1 and draw one empty frame. Measured again:
- residue against launcher only, at "hidden again": +0.23, +0.25 and +0.20 MB;
- 6.5 s later: +0.22, +0.25 and +0.19 MB;
- after the paint series: 18.07 MB against 32.02 MB.

The next history paint costs about 1 ms more. Section 10 uses +0.25 MB, the largest.

**The first 4.5 s after a history hide.** Until the block goes back, hidden private bytes in these runs are 29.34 to
29.74 MB at 1.5 s and 28.79 to 29.19 MB at 2.5 s. These runs have no history index; with the index rows of section 10
the value would be about 30.6 MB at 1.5 s. PERF-208 samples hidden memory from 1 s after a take, so with a full-size
preview this window would fail it.

**The preview at the pane's size.** The runs above hand Direct2D the 1920 × 1080 picture and let it scale. Plan 1.7
budgets the preview at the pane's size, so a second set of runs scales the picture to the pane's pixel size before it
reaches Direct2D. The picture is then 522 × 293 px, computed from the pane: 348 DIP wide at 150 %. It is drawn
without scaling (`FT_SPIKE_S2_PANE`); the full-size runs scaled the 1920 × 1080 picture into the same rectangle.
History-only runs, private MB (`s2b-pane-*.txt`):

| Fallback at hide | Drawn | 1.5 s after hide | 2.5 s | 4.5 s to 15 s | 30 s |
| --- | --- | --- | --- | --- | --- |
| none, run 1 / 2 | 24.90 / 23.92 | 22.33 / 22.40 | 21.23 / 21.30 | 21.23 / 21.30 | 21.05 / 21.09 |
| shrink and one frame, run 1 / 2 | 24.49 / 23.77 | 22.43 / 22.33 | 21.88 / 21.78 | 14.47 / 14.37 | 14.27 / 14.21 |

Renderer diagnostic, probe build:
- pane-sized preview, no fallback (`s2b-pane-probe-none-1.txt`): one block, 8.57 MB while drawn and 7.47 MB from 2.5 s
  after the hide;
- full-size preview with the fallback (`s2b-diag-probe-shrinkdraw1-1.txt`): one block, 15.89 MB while drawn, 15.34 MB
  at 2.5 s, and none from 4.5 s on (14.57 MB private).

With both changes, hidden private bytes 1.5 s after a history hide are 22.33 to 22.43 MB, 7.0 to 7.3 MB below the
full-size runs. The fallback is still needed: without it 21.2 to 21.3 MB stay. **Decision, both:** the preview's pixels
are scaled to the pane's size before they reach Direct2D, as 1.7 already budgets, and the target is shrunk and drawn
once at a hide from the history mode.

**Addendum, phase 6b (2026-12-06): a departure from the decision above.** The real history frame of phase 6b draws
each row's summary, source and time as text runs of their own, and the preview's lines. With many text runs in one
frame the software rasteriser draws on the system thread pool's workers, and the Direct2D factory keeps, for each
worker that drew, one heap block of 932,576 bytes, plus a block of its own (about 1 MB more in 20,448-byte blocks). The
spike's surface did not bring these in. With the 1 × 1 frame, the 01 memory steps followed by a history of twelve
texts gave 27.27, 28.24 and 30.29 MB 10.5 s after the history hide (launcher alone 18.9 to 19.0).

Measured by taking things away, probe build, history of twelve texts, against the hidden value before the view:
- residue 10.5 s after the hide +8.9 to +12.6 MB, of which: default heap busy +5.9 to +9.5 MB; other private regions
  +2.3 MB, which go back with the factory (below), so they are the rasteriser's; bytes allocated by this program's
  Rust code +0.01 MB (a counting allocator in the test build), so its heads, bodies and session are dropped; every
  new thread starts in the system's thread pool (`ntdll`), none is this program's (this history has no picture, so
  no thumbnail or preview pixels);
- no residue with an empty history, or with the rows not drawn; one row +2.6 MB, three rows +6.3 MB;
- the same with ASCII text only, grayscale or aliased text, or no bold;
- the 932,576-byte blocks: 4 in a run with +8.23 MB, 9 in a run with +12.88 MB, one per new pool worker; the spread of
  the three runs above is the number of workers the rasteriser happened to use;
- unchanged at 90 s; letting go of the target alone changes nothing; replacing the factory gives it all back at
  once: −2.56 to −2.81 MB against the value before the view, 5 rounds (the launcher's own scratch goes too).

**Decision (6b).** At a hide from the history mode the render target is let go and the Direct2D factory replaced by a
new one; no 1 × 1 frame. The preview is still scaled to the pane. Release build, 01 memory steps then twelve texts:
- 10.5 s after the history hide: 14.79 to 15.07 MB, 10 runs; the launcher alone at 6.5 s, same runs: 18.66 to 19.31;
- 1.5 s after it: 23.54 to 23.81 MB in 9 of 10 runs, 15.05 in one; 4.5 s: 14.98 to 15.25. The 8 MB that goes
  between 1.5 and 4.5 s is one private region outside the heaps, the window-size form of the launcher's own 4.0 MB
  drop after a hide (probe build: "other private" 10.50 MB at 1.5 s, 1.96 MB at 4.5 s);
- the launcher with a result list after the history, 6.5 s after its hide: 19.06 to 19.21 MB, 5 runs; against the
  same run's launcher alone: −0.02, +0.19, +0.36, +0.33, +0.22;
- three more history views, 6.5 s after each hide: 14.88 to 15.05 MB, no growth.

The pool's workers stay, idle (the system's threads; no thread of this program is left). The next frame in either
mode is drawn with a new factory, about 4 ms more on the window thread (4.3 to 4.7 ms against 0.5 to 0.8 ms for a
launcher frame, measured in the test build). From outside it is lost in the noise. Quick runs, 5 runs of 3 samples,
p95 key-down to the first final frame:
- PERF-01 right after a history view: 44.91 ms;
- PERF-01 otherwise: 45.77 ms, and 44.49 ms on main;
- PERF-201: 55.35 ms.

## 5. S3: sequence numbers

**Question.** The plan (1.4) registers the sequence number read before `CloseClipboard` as our own, and asks whether
that is the number the listener sees. It also asks whether an update is dispatched inside our write, and whether
reading a delayed format causes a second update.

**Method.** `s3.exe main <case>` in the private station (S9), with helper processes:
- a writer, a holder, a rival (spins on `OpenClipboard` and writes `rival-k`), a reader and a delayed writer;
- the listener uses the plan's retry schedule (0, 5, 10, 20, 40, 80, 160, 320 ms, then every 100 ms up to 800 ms);
- each update logs the number, the owner, the formats and the text.

The race scores four rules for telling our write from another's:
- the number read before `CloseClipboard` (the plan's);
- the number read right after `CloseClipboard`;
- the number before close plus the count of formats the system adds at close;
- `GetClipboardOwner()` equals our window when the update is handled.

**Raw values.**

Sequence number per step (`s3-formats-private.txt`, `s3-stable-private.txt`, 10 rounds):
- `EmptyClipboard` adds 1, each `SetClipboardData` adds 1.
- `CloseClipboard` adds one per synthesized format: 3 for text (16, 1, 7), 2 for a DIB (2, 17), 5 for text and DIB.
- The listener's update always carries the number after close: 10 of 10 rounds, for example registered 1077, seen
  1080.
- No update was dispatched inside our write sequence (0 in every case).

Race, 200 rounds unless stated:

| Run | Plan's rule right | Our own content captured as a copy | After-close rule | Before close plus formats | Owner rule | `rival-k` captured once with the rival's source | File |
| --- | --- | --- | --- | --- | --- | --- | --- |
| private | 97 | 103 | 200 | 200 | 200 | 200 | `s3-race-private-delay0.txt` |
| private, after-close read delayed up to 2 ms | 100 | 100 | 200 | 200 | 200 | 200 | `s3-race-private-delay2000.txt` |
| private, delayed text and DIB | 77 | 123 | 200 | 200 | 200 | 200 | `s3-race-delayed-private.txt` |
| interactive, 50 rounds | 24 | 26 | 50 | 50 | 50 | 50 | `s3-race-interactive.txt` |

In no round did a rival copy pass as ours under any rule. The rule fails only in the rounds where the listener's
read finds our own content still current. Our close's synthesized formats then raise the number past the registered
one, so our own write is captured as a copy.

The gap between our close and the listener's read (`s3-gap-private*.txt`, 100 rounds):
- Our thread does not handle messages between `CloseClipboard` and reading the number: the rival never changed the
  number within 50 ms, 0 of 100. Its `EmptyClipboard` waits on our window, the previous owner, for
  `WM_DESTROYCLIPBOARD`.
- Our thread handles messages after close: the rival changed the number 25 µs after our close returned at the
  earliest, p50 38 µs, max 5,116 µs, in 100 of 100 rounds.
- `EmptyClipboard` waited 5.0 s when the previous owner's thread did not handle messages.

Delayed formats (`s3-delayed-private.txt`, `s3-stable-private.txt`, 5 rounds each):
- Another process reading our delayed text, or the system's synthesized `CF_TEXT` of our text: no number change and
  no update.
- Another program's delayed text: one update when it is written. When that program exits, its
  `WM_RENDERALLFORMATS` render gives one more update: the number goes up by 1, the owner is no process, and the
  content is the same.

Bursts, 20 copies 0.1 s apart while a third process holds the clipboard 50 ms at random (`s3-burst-*.txt`):
- private station, 5 rounds: 100 of 100 captured in order, none given up, our longest hold 1.87 ms, the writer's
  longest wait to open 51.5 ms;
- interactive, 5 rounds: 100 of 100 in order, longest hold 4.42 ms.

**Result.** The plan's line fails. The number registered before `CloseClipboard` is never the number of the content
once closed: close adds 1 to 5 synthesized formats. Our own write is captured as a copy whenever no other program
writes in between, which in the race was about half the rounds and outside it is every take. The other parts of the
row pass:
- `rival-k` was captured once with the rival's source in every round;
- no update was dispatched inside our write;
- no second update came from reading our delayed format;
- bursts were complete and in order.

**Decision.** The io thread registers `GetClipboardSequenceNumber()` read right after `CloseClipboard` returns. Between
the close and that read it handles no message, so no other program can complete a write in between (gap test, 0 of
100). On each update it also treats `GetClipboardOwner() == io window` as ours. Both rules were right in every round
of every run. The marker-format fallback is not needed. Counting the synthesized formats was also right in every
round, but it depends on which formats the system synthesizes and is not used. The io window must handle messages
promptly: a rival's `EmptyClipboard` waits for it, and our own `EmptyClipboard` can wait 5 s on an owner that does
not. That wait is inside one call and can exceed the plan's declared 500 ms write deadline (REQ-286).

Another program's delayed content gives a second update with identical content when that program exits. It reaches
the pipeline as a new copy, and the duplicate rule of the spec decides what is stored.

## 6. S4: search cost

**Question.** The cost of `IndexedName::new` for a 2,000-character name, and of the plan's fast path (1.5) per key over
the benchmark history.

**Method.** `s4.exe`, in the style of `examples/bounds.rs`, release build. It runs on the repository's matcher as it
stood before main was merged into this branch, in `ft-launcher-core`; the merge moved that code unchanged to
`ft-common`.
- 1,600 texts of exactly 2,000 characters: two fifths Latin prose, two fifths Han prose, one fifth mixed. The spec's
  benchmark texts are at most 2,000 characters, so this is the long end.
- Every prefix of 9 queries, 85 keys, 7 runs each.
- The reference path once per key, and a check that the hit sets agree.
- Fast path as in the plan: literal on `flat`; a first-unit filter; `match_name` on a head of 24 units or 64
  characters at most; the reference path otherwise.

Raw files: `s4.txt`, `s4-run2.txt` (the same build again) and `s4-grow.txt` (the fallback).

**Raw values.**
- `IndexedName::new` for one 2,000-character name, 50 runs:
  - median: Latin words 0.141 ms, Han 0.259 ms, one Latin run 0.136 ms, mixed 0.188 ms;
  - maximum 0.452 ms;
  - computed size 112,088 bytes.
- Build of `flat` and the heads for 1,600 texts: 70.9 ms. `flat` 5,882,761 bytes (5.61 MB); heads 4,216,872 bytes
  (4.02 MB, computed). Both are under their caps of 16 and 8 MB.
- Per key, worst of 7 runs, over 85 keys:

| Run | Median of the worst | p95 | Max | Keys over 100 ms | Hit sets equal to the reference |
| --- | --- | --- | --- | --- | --- |
| Plan's fast path | 0.77 ms | 564.32 ms | 646.13 ms | 17 | 85 of 85 |
| Plan's fast path, run 2 | 1.21 ms | 574.42 ms | 640.10 ms | 17 | 85 of 85 |
| Head sized to the query | 0.91 ms | 20.56 ms | 20.85 ms | 0 | 85 of 85 |

All 17 slow keys are keys 29 to 45 of `alpha bolt cedar delta echo flux grove harbor`. A query with at least
as many characters as the head has units (24) goes to the reference path for every item that passes the
first-unit filter: 858 items, 231 to 646 ms. The other 68 keys took at most 2.24 ms. In both runs, keys 32 to 41
took about twice as long as their neighbours (440 to 500 ms against 230 ms) on the same work. This was not explained;
the raw values are kept.

**Result.** The plan's line fails for long queries: PERF-202 allows 100 ms.

**Decision.** When the cached head has no more units than the query has characters, the worker builds a head for this
query only. It is the shortest prefix of 128 characters doubled until it holds more units than the query has
characters. It is dropped after the search. The plan's argument still holds: a head with more units than the query has
characters gives the same answer as the whole name. The reference path remains for names no longer than such a
prefix. Measured again: worst key 20.85 ms, hit sets equal for all 85 keys. At PERF-210's 10,000 items (8,000 texts)
the worst key would be about 104 ms (computed, 5 × 20.85), against the declared 300 ms. The differential test of the
plan covers the new head.

## 7. S5: focus back and one paste

**Question.** After a take, whether the origin window comes back to the front and receives exactly one paste. The
modifiers the user holds must not change the result. The row also pins the neutral key code.

**Method.** `s5.exe <target> 20`, through the repository's desktop-test kit, whose guard refuses input to any window
the test did not start. A stand-in for the history window (a top-most popup on the hotkey Ctrl+Alt+Shift+F9) does
the take of plan 1.6:
- it puts a fresh token on the clipboard, hides, and calls `SetForegroundWindow` on the origin;
- it waits up to 500 ms for the origin to be in front;
- if Alt or Win is down, it sends the neutral key down and up;
- it releases the Shift, Alt and Win keys that are down;
- it sends Ctrl+V, or only V when Ctrl is already down.

For each run the harness:
- clears the target's text and sends the hotkey;
- presses the held modifiers, then the trigger: Enter, Ctrl+Enter, or a right-click menu with "Paste" and "Copy
  only";
- releases the modifiers 60 ms after the take.

A run is right when all of these hold:
- the target's text is exactly the token for a paste, or unchanged otherwise;
- the target is in front and not in menu mode;
- the clipboard holds the token.

Ctrl+Enter is not run with Win held (Win+Ctrl+Enter is a system shortcut) or with Ctrl held (it is the same chord).
Enter with Shift is the copy-only take. Targets:
- `editor`: the repository's editor probe;
- `richedit`: a RichEdit window with a menu bar, standing in for Notepad (section 12).

Neutral key 0xE8, which Windows leaves unassigned. Raw files: `s5-editor-retry.txt`, `s5-richedit-retry.txt`,
`s5-<target>-neutral0*.txt`.

**Raw values** (runs right of runs made):

| Trigger | none | Shift | Alt | Win | Alt+Shift | Ctrl |
| --- | --- | --- | --- | --- | --- | --- |
| Enter, editor / richedit | 20 / 20 | 20 / 20 (no paste) | 20 / 20 | 0 / 0 of 20 | 20 / 20 (no paste) | 20 / 20 |
| Ctrl+Enter | 20 / 20 | 20 / 20 | 20 / 20 | — | 20 / 20 | — |
| Menu "Paste" | 20 / 20 | 20 / 20 | 20 / 20 | 20 / 20 | 20 / 20 | 20 / 20 |
| Menu "Copy only" (no paste) | 20 / 20 | 20 / 20 | 20 / 20 | 20 / 20 | 20 / 20 | 20 / 20 |

- Enter with Win held never reached the stand-in: no take was reported in any of the 40 runs. Windows 11 does not
  deliver Enter to a window while Win is down, so no take happens. This is the system's behaviour, not a failed
  paste.
- In the richedit run the origin was back in front within 7.5 to 12.0 ms of the take, the largest time of each cell;
  per-run times were not kept. The editor run's later cells overlapped another worker's build (section 12), so its
  times are not used.
- No person's input was recorded during these runs.

Control without the neutral key:
- Alt or Alt+Shift held, all triggers: 80 of 80 right for each target.
- Win held, menu "Paste" and "Copy only", editor: 0 of 10 right. Each time the origin was in front 6.4 to 9.7 ms after
  the take; then releasing Win opened the Start menu, which took the foreground, and the paste was lost.

**Result.** Pass: every take that reached the window gave exactly one paste or none as expected, 840 of 840 runs over
both targets. **Decision.** The plan's line is kept. The neutral key is pinned at 0xE8. It is sent before releasing Win
or Alt. It is required for Win; for Alt these targets did not need it, and it is kept for both. The fallback
(waiting for the foreground change event) is not needed.

### 7.1 The paste's moment (phase 6c, 2026-12-07)

**Finding.** In PERF-204 loops with the real history window, about 1 paste in 120 to 200 reported Sent did not
arrive. The editor was in front with the keyboard focus, and every key event was inserted. The cause was explorer.exe
reading the change our take had just written:
- explorer opens the clipboard right after each write;
- a standard edit box's paste that opens it during one of those holds fails and inserts nothing.

The cause was confirmed three ways:
- with a rival listener holding the clipboard for 0, 1, 5, 20 and 50 ms, the losses were 0, 0, 2, 18 and 20 of 20 takes;
- every loss had the rival holding at the paste;
- a 400-take loop with a watcher of every holder caught 7 real losses, each during an explorer hold.

**Measurement** (two 400-take loops with the watcher, which looks every 0.5 ms or spins without sleeping):
- explorer's burst is about 4 to 6 holds per write, mostly under 0.3 ms long;
- it begins 13 to 45 ms after the write and ends by about 60 ms (p90), the latest about 85 ms;
- a sleeping poll, which looks at most every 0.513 ms on this system, sees about 1 hold in 14.

A replay of the recorded takes compared these rules:
- a quiet time counted from the write: it cannot wait for a burst that has not begun, and makes things worse;
- racing ahead of explorer: its reads were under way at the paste in about a third of the takes;
- a floor: no collision at 80 ms in either loop.

**Rule** (decided by the owner on 2026-12-07), in `ft-clip-win/src/paste.rs`:
- the keys go no earlier than `PASTE_FLOOR`, 80 ms after the take's write completed;
- from then on they go at the first look that finds the origin in front with the keyboard focus and no holder of
  the clipboard, all read-only, with no quiet time;
- after `PASTE_CAP`, 200 ms counted from the floor, they go anyway, to the origin in front only;
- the looks are `PASTE_POLL` apart: asked 250 µs, about 0.5 ms;
- the trace of the holds and the watcher are compiled into test builds only (feature `diag`).

The floor is tuned to this machine's explorer. Another program that reads the clipboard may hold it later. Our paste's
result cannot be known (REQ-283), so the race is narrowed, not closed: on a loss, the content is still on the
clipboard and pasting by hand gives it.

## 8. S6: a 1 MB text preview

**Question.** Whether a 1 MB text, one line of 1,048,576 characters included, can be shown in the preview pane in
time and memory.

**Method.** `s6.exe 5`. It uses the launcher's renderer setup: a software Direct2D target, DirectWrite, Microsoft
YaHei UI 13 DIP, and a pane of 380 × 424 DIP at 150 %. Each run starts a fresh child, which draws one empty frame.
The parent then reads the child's private bytes and tells it to go. The child reads the UTF-16 file, indexes the line
breaks, lays out and draws the lines in view, and reports the time. The parent reads private bytes again 0.5 s later.

Modes:
- `view`: a logical line longer than 4,096 UTF-16 units is laid out in pieces of 4,096;
- `naive`: each line in view is laid out whole.

Raw file: `s6.txt`, 5 runs per row.

| Text | Mode | Read to end of first paint, ms (runs) | Private after minus before, MB | Laid out |
| --- | --- | --- | --- | --- |
| 1 MB of 80-character lines | view | 4.7 3.7 3.8 4.0 4.5 | 4.12 to 4.14 | 12,866 lines indexed; 13 layouts, 1,045 units |
| one line of 1,048,576 characters with spaces | view | 3.4 3.5 3.4 4.8 3.4 | 4.67 to 4.73 | 1 layout, 4,096 units |
| the same | naive | 124.9 124.3 134.8 121.8 123.2 | 4.78 to 4.83 | 1 layout, 1,048,576 units |
| one line of 1,048,576 characters without a space | view | 3.6 3.8 3.3 3.4 3.6 | 4.66 to 4.95 | 1 layout, 4,096 units |
| the same | naive | 100.5 99.2 98.7 99.7 99.4 | 4.56 to 4.92 | 1 layout, 1,048,576 units |
| 1 MB of Han lines, 40 characters each | view | 3.5 2.2 2.6 3.4 2.2 | 2.27 to 2.30 | 8,665 lines indexed; 13 layouts, 520 units |

**Result.** Pass. The view mode reaches the first frame in at most 4.8 ms, well inside PERF-203's 100 ms. Its
private bytes are at most 4.95 MB, which includes the 2 MB UTF-16 text. Laying out a long line whole takes 99 to 135
ms and would miss PERF-203.

**Decision.** The plan's line is kept: lay out the lines in view only, a long line in pieces of 4,096 units that do
not split a surrogate pair. The edit-control fallback is not needed. The shown budget's "text preview" row changes
from 4.00 MB (guess) to 4.95 MB (measured), and the shown total of 1.7 rises by 0.95 MB.

## 9. S9: a private clipboard for headless tests

**Question.** Whether a test process can get a clipboard of its own, leaving the operator's untouched.

**Method.** `s8.exe` (the program's file name predates the plan's numbering). The parent reads the interactive
sequence number and starts a child. The child creates an unnamed window station and a desktop in it, sets them for
its thread before creating any window, runs a listener, and makes 20 copies 0.1 s apart. Helpers started by the
child join the same station through `OpenWindowStationW` and `OpenDesktopW`; children do not inherit it. In the
"quiet" runs the parent writes nothing; in the others it writes the interactive clipboard twice as a control.

**Raw values.**
- Quiet runs, 3 of 3 (`s9-quiet-run1..3.txt`): the interactive number 2409 before and after. The child's listener saw
  20 of 20 of its own copies, in order. The parent's interactive listener saw no update.
- Control runs, 3 (`s9-run1..3.txt`): the interactive number moved only by the parent's own two writes (10). The
  child saw neither of them.
- A named window station gave "access denied" for this standard user (`s8-run1.txt`); an unnamed one works.

**Result.** Pass. **Decision.** The plan's line is kept: headless clipboard tests run in a private window station,
created unnamed. Every helper process joins it explicitly.

## 10. Hidden memory with measured values

The plan's table (1.7, hidden, benchmark size), with the rows S1 and S2 decided and the launcher row measured on this
branch. Spec unit: MB = 1,048,576 bytes.

| Structure | MB | Label |
| --- | --- | --- |
| Launcher hidden after the 01 memory steps on the 01 benchmark catalog ("hidden again", 1.5 s after the hide): 22.91, 22.73, 22.93; the largest | 22.93 | measured (S2, launcher-only arm) |
| Index, texts: 1,600 × (128 + 208 bytes) | 0.51 | computed |
| Index, files: 300 × (128 + 96 bytes) | 0.06 | computed |
| Index, images: 100 × 128 bytes | 0.01 | computed |
| Maps by id and by hash, zone lists | 0.15 | computed |
| Source name table | 0.02 | guess |
| Two permanent threads, two modules | 0.09 | computed |
| Residue of the history mode, with the S2 fallback: +0.23, +0.25, +0.20; the largest | 0.25 | measured (S2) |
| An image this program put on the clipboard, delayed `CF_BITMAP`, after a paste: +0.01 to +0.03; the largest | 0.03 | measured (S1) |
| `flat` cache, head cache, query-sized heads, text bodies, thumbnails, preview pixels, worker threads | 0 | by design: dropped at hide |
| **Total** | **24.05** | measured 23.21, computed 0.82, guess 0.02 |

**The hidden total is 24.05 MB, at most 28 MB: the owner's gate is met** for the settled hidden state, 3.95 MB under
28 MB and 5.95 MB under 30 MB. Without the S1 decision the same rows give 31.97 MB (`CF_DIB` stays charged, +7.92);
without the S2 fallback they give 36.91 MB (the history block kept, a residue of 13.11 instead of 0.25).

**The first 4.5 s after a hide from the history mode** are above the settled value. That is the time the rasteriser
takes to give its block back:
- full-size preview, without the index rows: 29.34 to 29.74 MB at 1.5 s, about 30.6 MB with them (computed: 29.74 +
  0.82 + 0.02 + 0.03). That would fail both the gate and PERF-208.
- preview scaled to the pane, as adopted: 22.33 to 22.43 MB at 1.5 s, about 23.3 MB with the index rows (computed:
  22.43 + 0.87). That is under 28 MB.

Those runs drew the history size from a fresh start; the transient after the full 01 sequence with a pane-sized preview
was not measured. Phase 7's PERF-208 run samples it.

**Phase 6b.** With the departure of section 4's addendum (the factory replaced at a history hide), the residue row is
+0.36 MB, the largest of 5 runs (the launcher used after a history view of twelve texts, against the same run's
launcher alone), and the total 24.16 MB: 3.84 MB under 28 MB, 5.84 MB under 30 MB. Right after a history view, before
the launcher draws again, hidden bytes are 4.0 MB below the launcher alone. The first seconds after a history hide,
after the full 01 sequence, measured: 23.54 to 23.81 MB at 1.5 s in 9 of 10 runs (15.05 in one); about 24.7 MB with
the index rows (computed: 23.81 + 0.87); 14.98 to 15.25 MB from 4.5 s.

## 11. Not run, and the owner's steps

**S7, pictures with alpha in two real editors.** Not run. The plan's row says it is done by hand. Judging a pasted
picture in two real editors is the owner's call, and both editors would run in the owner's session. S1 settles what
the system hands a reader from our `CF_BITMAP`: the pixels and the fourth byte unchanged, as a bit-field `CF_DIB`.
Steps:
1. In the first build that can take an image, copy a picture with transparent parts from a program that writes
   `CF_DIBV5`.
2. Take it from the history into two editors, for example Paint and a word processor.
3. Note whether the transparent parts look right in each.

**S8, the listener after lock, sleep and remote desktop.** Not run: the agent must not lock the workstation, sleep the
machine or disconnect a session. The logger `C:/dev/ft-spikes-02/target/release/s8log.exe` is built for the owner. It
logs:
- the time, each `WM_CLIPBOARDUPDATE`, the sequence number, the owner's image name and the formats;
- session and power messages.

It logs no clipboard text except a text that starts with `s8-`. Steps:
1. Start `s8log.exe plain` in a console. It prints the log file's path (`C:/dev/ft-spikes-02/raw/s8-plain-<time>.log`).
2. Copy the text `s8-start` from any editor; the console shows a `marker "s8-start"` line.
3. Lock (Win+L), unlock, copy `s8-lock`.
4. Switch user to another account and back, copy `s8-switch`.
5. Sleep (Start, Power, Sleep), wake, copy `s8-sleep`.
6. From a second machine, connect by Remote Desktop and copy `s8-rdp-in` in the remote session. Disconnect, sign in
   at the console, and copy `s8-rdp-back`.
7. Close the console (Ctrl+C), then repeat steps 1 to 6 with `s8log.exe reregister`. On unlock, reconnect, switch back
   and resume, it removes the listener, adds it again, and does one catch-up read when the number changed.
8. Send both log files. Pass for `plain`: every marker has its own update line. If a marker is missing from `plain`
   but present in `reregister`, the plan's re-registration and catch-up read are kept (they are in the plan either
   way).

## 12. Disclosures

- **Three runs without the lock.** After a failed build, an older binary of the S9 program ran three times without
  `C:/dev/ft-desktop.lock`. Each run wrote the interactive clipboard twice (the control writes) and put the saved text
  back. The runner now checks that a binary is newer than its source before starting it.
- **Notepad replaced.** The plan's S5 row names Notepad. The runs use a RichEdit window with a menu bar, started by the
  harness, instead. The repository's desktop-test kit injects input only into windows of processes the test started.
  The Windows 11 Notepad is a packaged app that restores its tabs, so test text would stay in the owner's Notepad
  session.
- **One S2 arm not completed.** A fourth arm applied the fallback at every hide, the launcher's included. It stopped
  in all three rounds at the same step: after the launched probe window closed, the kit found no foreground window
  and refused to send the next key. No input was injected. In round 3 a person used the mouse during that arm (21,483
  events). The three arms above completed in every round. The fourth arm's question, the cost of the fallback at
  launcher hides, is not answered; the decision applies the fallback only at history-mode hides.
- **A build during the lock.** Another worker ran a full workspace test run from about 22:23 to 22:27 while this
  work held the lock; its lock watcher misread the lock. That window overlaps the last cells of the S5 editor run
  (22:19 to 22:24). Its pass counts stand; its times are not used. Every other measurement in this document was taken
  before 22:23 or after 22:35.
- **S5's first attempts.** The first editor run stopped at the Ctrl+Enter cells: a person used the mouse and keyboard
  (7,275 events), and the kit refused to send a key to the person's window; nothing was injected there. Its stand-in
  process survived the stop. Two richedit attempts then hung for about ten minutes each while holding the lock,
  because the target name was also the name of the child's subcommand. Neither injected input. The harness now kills
  its children when it stops, and the subcommand was renamed. After the first hang the saved clipboard text was put
  back about a second after the lock had been released. The results above come from the complete runs that followed.
- **The worktree.** The S2 patch lived in a detached worktree at `C:/dev/ft-spikes-02/s2-tree`, which is removed. The
  prototypes changed no file of this branch; this document is the only file the task adds.

Dependency changes: none.

## 13. Implementation notes

What the test vectors of 6c take from the implementation's notes (spec 02, chapter 4: CI-01 to CI-05, CI-09).
Phase 7 completes the rest of the notes the spec asks for.

- **The data.** The history is kept in `<data folder>\clipboard\`: `history.log`, and one file per large body in
  `blobs\`, named by the item's id: `<id>.txt` for a long text, `<id>.px` for a picture's pixels and `<id>.th` for its
  thumbnail.
- **Texts kept inline.** A text of at most 8 KiB as UTF-16LE (4,096 code units) is kept inside its record in
  `history.log`. A longer one is kept in `blobs\<id>.txt`, and its record keeps the text's length, its digest and its
  row summary. CI-09 and CI-10 use a text L longer than 4,096 code units, so that L has a file of its own.
- **A long text's body damaged (CI-09).** Change one byte of `blobs\<id>.txt` and keep the file's length, for example
  the byte at offset 100 with its bit `0x20` flipped. The digest no longer matches, so the text cannot be read. The
  row keeps the summary from the record until a preview or a take finds the damage (REQ-243).
- **A picture's pixels missing (CI-01).** Delete `blobs\<id>.px`.
- **A picture's pixels damaged at the same length (CI-05).** Change one byte of `blobs\<id>.px` and keep the file's
  length, for example the byte 100 bytes before its end with its bit `0x20` flipped. The checksum over the pixels
  then fails. The tests damage the file while the history window is hidden.
