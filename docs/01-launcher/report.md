# 01-launcher: phase 4 report

What was measured and tested for `specs/01-launcher.md`, how, and with what result. Requirements and vectors are
named by the spec's ids. Entries of `specs/GAPS.md` are named by their position in that file.

## 1. Machine, system and build

| Item | Value |
| --- | --- |
| Processor | Intel Core i7-12700K, 20 logical processors |
| Memory | 31.8 GB |
| Graphics | NVIDIA GeForce RTX 5070 Ti and Intel UHD 770 |
| Display | one monitor, 2560 x 1440 at 150 % (work area 2560 x 1368) |
| System | Windows 11 Pro 25H2, version 10.0.26200.9974, en-US display language |
| Input method | Chinese (Simplified) input method active, Chinese mode for new windows |
| Toolchain | Rust 1.85.0 |
| Code measured | the launcher and the harness at commit `2e778e3`, the last commit that changes behaviour: every answer of `specs/GAPS.md` and every ruling of the lead on the third review (confirmed by the code owner on 2026-12-04) is in it, and no stop is left (section 6). After it, `f8fafc5` changes the waits of one headless test (section 7b), `d0d9fcb` and the commit that records the code owner's confirmation of the lead's rulings change comments only, and the other commits change only `docs/`; none of them changes the launcher or the harness, so they were not measured again. Spec final v2's matcher change `1e1ea28` was measured again in full (section 10) |
| Launcher build | `cargo build --release --bin finaltools --target-dir target/measure`: release profile, no features, so none of the test switches and no state file |
| Harness | `tests/perf.rs`, built with `cargo test --release --features desktop-tests --test perf`; it is a separate process |

**No hook.** The measured launcher is the plain release binary. It takes `--data-dir`, which every build has;
nothing was added to it for measuring. Everything is read from outside its process: the window's visibility
(`IsWindowVisible`), the foreground window, the focus window of the launcher's thread (`GetGUIThreadInfo`), the
screen's pixels (`BitBlt` from the screen device context), and the process's times (`GetProcessTimes`) and
memory (`GetProcessMemoryInfo`).

**Benchmark catalog.** A temporary data folder holds the test hotkey (Ctrl+Alt+Shift+F9; Alt+Space is taken on
this machine by another program) and, as user items, the 2,000 benchmark names of
`ft_launcher_core::bench::bench_names(2000)` (one empty file per name in a temporary folder) plus two test items:
a probe program that PERF-03 opens and a 25-character name that PERF-08 types. The launcher's other sources are
this machine's own Start menu, desktop and packaged apps, read only. See section 3 for what they contributed.

**Typing.** Characters are injected as Unicode characters. With the Chinese input method in Chinese mode, Latin
letters go into composition even then, so the measurements type committed characters: Han characters and
digits, which reach the input box directly.

## 2. Performance

Each timing was taken 32 times (36 for PERF-02) in one full run on commit `2e778e3`, with the declared values
unchanged: 32 samples per timing and a 600-second idle window. p95 is the nearest-rank 95th percentile, as the
spec measures. All raw values are listed under the table.

| Budget | Spec limit | Measured: p50 / p95 / max | Result |
| --- | --- | --- | --- |
| PERF-01 hotkey to visible and ready for input | 0.1 s | in front with the input focused: 8.36 / 12.64 / 13.47 ms; first screen frame equal to the final one: 36.53 / 46.52 / 56.14 ms | pass |
| PERF-02 one character to its results | 0.1 s | first screen frame equal to the final one: 31.01 / 37.31 / 41.97 ms | pass |
| PERF-03 Enter to the window gone | 0.1 s | not visible: 1.14 / 1.77 / 1.97 ms; first screen frame without the window: 15.79 / 19.72 / 19.98 ms; the item opened 32 of 32 times | pass |
| PERF-04 start to summon and type | 1 s | 60.35 / 87.53 / 113.89 ms (warm starts) | pass for warm starts; a start right after boot is in section 5 |
| PERF-05 source change to the catalog | declared 10 s | a watched folder alone: 894.56 / 1,049.53 / 1,161.22 ms; this machine's real sources with a watched folder in the user desktop's place: 892.33 / 1,061.75 / 1,075.66 ms (release indexer) | pass, on this machine's own sources too |
| PERF-06 idle processor use, hidden | declared at most 0.1 % of one logical processor over 600 s, from 60 s after the last hide | 0.047 s of processor time in 600.0 s: 0.0078 % (three steps of the 15.6 ms counter) | pass |
| PERF-07 memory, hidden | 30 MB | private bytes: 13.5 MB before the first summon, 22.6 MB after use, 22.0 MB after the idle window (working set 37.1, 67.5, 67.4 MB) | pass; section 2a |
| PERF-07 memory, shown | 80 MB | private bytes, sampled after each PERF-01 and PERF-02 sample: max 29.50 MB (p50 27.73) | pass |
| PERF-08 20 characters in one burst | every key taken, final result for the whole input | 32 of 32 bursts with all 20 characters in the input box and the final view equal to that of the whole input; last character to that view: 36.41 / 49.26 / 52.89 ms, inside the PERF-02 limit | pass |

Every budget passes. PERF-04's maximum, 113.89 ms, is the first start of the run (process start to the log line
90.22 ms, against about 35 ms for the others). PERF-06 is three ticks of the 15.6 ms processor-time counter in
600 s (one on `ad17a9e`); still less than a tenth of the declared figure. PERF-08 is faster than on `ad17a9e`
(p95 49.26 against 82.75 ms), with the matcher that walks the indexed name (`4b7582d`). The other figures are
within a few milliseconds or a few hundred kilobytes of the run on `ad17a9e`.

**PERF-05's rise is not the code.** Its p95 was about 0.87 s in the run on `63e6543` and about 1.05 s in the runs
on `ad17a9e` and `2e778e3`. The indexer and the scanner have not changed since `63e6543`; the catalog build
changed only to follow the answers. Measured again:

| Run | Commit | Watched folder alone: p50 / p95 | Real sources: p50 / p95 |
| --- | --- | --- | --- |
| PERF-05 alone, three rounds, the two commits in turn, each a fresh process | `63e6543` | not run | 823.65 / 876.52, 828.10 / 872.31, 828.09 / 876.79 ms |
| the same | `817dee5` (same indexer, scanner and catalog code as `2e778e3`) | not run | 828.49 / 870.05, 829.51 / 870.55, 825.35 / 872.47 ms |
| full measurement, today | `2e778e3` | 894.56 / 1,049.53 ms | 892.33 / 1,061.75 ms |
| full measurement right after it, same conditions | `63e6543` | 982.32 / 1,682.98 ms | 909.50 / 1,056.35 ms |

The earlier commit gives the same figures as the current one when both are measured under the same
conditions: about 0.87 s when PERF-05 runs alone, about 1.05 s (and once 1.68 s) at the end of a full run. The
earlier 0.87 s was the condition of that day's full run. In every run the samples grow with the number of
shortcuts already in the watched folder (from about 0.79 s); they grow faster at the end of a full run, for
both commits. Why the machine is slower there was not established; it is not in the launcher's code.

PERF-01, PERF-02 and PERF-06 above were measured in full on the final code. It releases nothing at hide
(section 2a says why), so there is no separate case of a summon after a hide that released resources.

**A regression found and fixed during the earlier measurement.** The first full run on the corrected indexer
(commit `3228429`) gave PERF-02 a p95 of 212.31 ms and PERF-08 a p95 of 421.69 ms, every third burst late. The
cause: a shown window has its unwatched sources rescanned every 5 seconds, each rescan sent a catalog even when
nothing had changed, and each catalog made the window prune its icon cache by making the key of all 2,000 user
items once per cached icon (1.2 ms per icon in the release build). Fixed in `5597890`: the keys are made once
per catalog, and a rescan that changes nothing sends nothing; each fix has a test that fails without it.

**Methods.**

- **PERF-01.** The editor probe is in front. The harness holds Ctrl+Alt+Shift, then takes the time and sends
  the F9 key-down. It then polls until the launcher window is visible, is the foreground window, and its input
  box is its thread's focus window. It then keeps capturing the window's rectangle from the screen until 450 ms
  have passed since the key-down. The frame time is that of the first capture equal to the last one; the input box is masked
  because its caret blinks.
- **PERF-02.** Each sample types one character into the empty input of a shown window: 26 Han characters and
  the 10 digits. Each one was typed once beforehand, so its icons were already loaded. The time runs from just
  before the injection to the first screen capture equal to the settled view, with the input box masked. The
  harness also checks the input box holds the character.
- **PERF-03.** A probe program (a user item) is searched for and highlighted. The time runs from the Enter
  key-down to `IsWindowVisible` turning false (sampled continuously), and to the first capture of the window's
  rectangle that differs from the shown window. The probe's window had to appear each time.
- **PERF-04.** A new launcher process on the benchmark data folder. The harness watches the launcher's log for
  the line saying the hotkey is registered, then presses the hotkey once. The time runs from just before the
  process is created to the window being visible, in front and focused; typing then had to reach the input
  box. Waiting for the log line adds its own delay, so these times are upper bounds. Process start to that log
  line: 35.62 / 60.87 / 90.22 ms. These are warm starts: the files are in the system's cache, which a start
  right after boot is not.
  An earlier attempt, pressing the hotkey every 15 ms until the window showed, kept only the starts whose
  first show took under 15 ms. Its numbers are not used.
- **PERF-05.** The release-built indexer (`ft_launcher_win::indexer`) runs twice: on a temporary Start menu
  folder alone, and on this machine's real sources (read only) with a temporary folder in the user desktop's
  place, so the catalog holds the real entries, including those whose shortcuts disagree. The time runs from just before a shortcut file is created to the first published catalog
  that holds it. The shortcuts are 2 seconds apart, so the burst cap does not apply. This covers the watched path: the 750 ms
  quiet period plus the scan. The unwatched path (packaged apps) cannot be changed here without installing a
  package; it is held by the rescan rule in design.md and by
  `failures::an_unwatched_source_is_kept_within_the_bound_while_shown`. The step from catalog to search results
  is the PERF-02 path.
- **PERF-06.** Kernel plus user time from `GetProcessTimes`, at the start and end of 600 seconds. The window
  starts 65 seconds after the last hide; nothing was injected and no other test ran during it.
- **PERF-07.** `PrivateUsage` from `GetProcessMemoryInfo` decides pass or fail; the working set is given
  beside it. "Shown" samples are taken with the window up: empty input during PERF-01, results with icons
  during PERF-02.
- **PERF-08.** A user item named with 25 Han characters. Its first 20 were typed slowly once, and the settled
  view was kept as the reference. Then, 32 times, all 20 characters went in one injection of 40 key events.
  The harness checks the input box holds all 20, and that the final screen view equals the reference. The time
  runs from the injection returning to the first capture equal to the reference.
- **Screen captures.** One capture of the window takes 12.58 ms on this machine. Frame times therefore carry
  up to about 13 ms of sampling step, plus the compositor's frame delay, and are upper bounds of when the
  pixels were on screen.

**Raw values (ms unless stated), commit `2e778e3`.**

```text
launcher: target/measure/release/finaltools.exe
catalog: 2000 benchmark user items, 2 test user items, plus what this machine's own sources publish
real source StartMenuUser: ok, 56 items (258.2 ms)
real source StartMenuCommon: ok, 80 items (137.3 ms)
real source DesktopUser: ok, 29 items (55.9 ms)
real source DesktopCommon: ok, 14 items (21.1 ms)
real source PackagedApps: ok, 48 items (231.1 ms)
real sources, scanned once: 8 names with one target whose shortcuts disagree on arguments or start directory; 7 decided by the source order, 1 by the shortcut file path within one source
real sources: every source scanned and the catalog published after 226.7 ms; 160 entries
  catalog entries from StartMenuUser: 48 (Fresh)
  catalog entries from StartMenuCommon: 58 (Fresh)
  catalog entries from DesktopUser: 4 (Fresh)
  catalog entries from DesktopCommon: 2 (Fresh)
  catalog entries from PackagedApps: 48 (Fresh)
PERF-04 process start to the hotkey registered, as the log shows it: n=32 p50=35.62ms p95=60.87ms max=90.22ms
  raw (ms): 90.22 34.04 32.89 34.89 35.62 60.87 32.78 33.68 34.30 34.94 36.92 31.04 41.95 39.37 42.98 43.47 34.15 36.20 33.27 41.38 40.99 40.07 35.26 35.55 34.07 36.94 40.97 41.81 44.96 36.86 32.72 29.92
PERF-04 process start to summoned, in front and focused (the hotkey pressed once, right after the log line): n=32 p50=60.35ms p95=87.53ms max=113.89ms
  raw (ms): 113.89 60.96 56.96 60.34 60.85 87.53 60.06 58.04 58.92 59.08 58.94 54.24 67.44 63.41 66.91 67.70 56.84 58.74 59.61 66.31 63.35 65.10 59.69 60.35 57.56 62.46 63.67 64.71 68.72 61.25 57.21 57.21
launcher log after 5.7 s: 0 scan problem or panic lines
PERF-07 hidden, never shown: private 13.5 MB, working set 37.1 MB
window: RECT { left: 800, top: 273, right: 1760, bottom: 423 }
one screen capture of the window: 12.58 ms
PERF-01 key-down to shown, in front, input focused: n=32 p50=8.36ms p95=12.64ms max=13.47ms
  raw (ms): 7.68 7.12 12.17 8.62 6.43 9.69 7.70 7.72 9.73 7.64 8.03 6.76 8.36 7.39 7.02 9.34 8.28 8.90 6.58 7.08 8.65 12.64 6.96 8.54 10.10 9.65 9.31 10.39 13.47 7.24 10.09 8.76
PERF-01 key-down to the first screen frame equal to the final one (input box masked): n=32 p50=36.53ms p95=46.52ms max=56.14ms
  raw (ms): 34.51 41.38 56.14 43.96 34.44 37.84 40.72 32.70 35.63 42.45 45.00 35.18 36.76 39.68 43.90 33.83 30.80 44.32 36.12 46.52 34.99 43.18 40.41 34.43 34.74 33.14 34.49 37.15 41.39 31.54 32.29 36.53
PERF-02 character injected to the first frame equal to the final one: n=36 p50=31.01ms p95=37.31ms max=41.97ms
  raw (ms): 41.97 25.97 35.83 30.04 30.76 31.06 26.79 33.89 37.06 29.08 32.78 32.91 31.58 29.18 37.31 33.32 29.56 28.76 30.58 31.76 28.48 27.20 28.55 31.93 35.21 31.01 28.36 32.51 36.11 32.89 30.23 28.73 31.13 27.49 28.89 31.97
PERF-08 query: "微信网易云音乐记事本计算器腾讯会议银行客"
PERF-08 bursts with a character missing or a final view not that of the whole input: 0 of 32
PERF-08 last character injected to the first frame equal to the whole input's view: n=32 p50=36.41ms p95=49.26ms max=52.89ms
  raw (ms): 36.00 35.07 35.88 25.31 36.46 38.67 41.52 22.80 49.26 40.70 26.57 38.04 36.41 27.69 27.87 23.66 28.32 28.84 41.16 38.02 27.98 42.32 37.65 36.21 38.31 52.89 40.81 38.41 38.88 35.04 27.60 38.13
PERF-03 probe opened: 32 of 32
PERF-03 Enter key-down to the window not visible: n=32 p50=1.14ms p95=1.77ms max=1.97ms
  raw (ms): 1.77 0.90 0.97 0.83 1.15 1.23 1.38 1.24 1.28 0.87 1.61 1.14 0.96 1.09 1.40 1.49 1.02 1.16 1.05 1.06 1.37 0.99 1.28 1.77 1.02 1.14 0.96 1.97 1.63 1.46 0.93 0.94
PERF-03 Enter key-down to the first frame that differs from the shown window: n=32 p50=15.79ms p95=19.72ms max=19.98ms
  raw (ms): 14.98 15.79 17.88 15.24 19.98 18.81 14.55 15.58 16.10 14.85 16.86 17.80 15.46 15.85 17.49 16.78 17.63 11.79 11.82 16.23 15.23 14.38 13.52 18.81 14.59 14.21 15.99 19.72 15.09 16.69 17.83 12.20
PERF-07 hidden after use: private 22.6 MB, working set 67.5 MB
PERF-07 shown, private MB, sampled after each PERF-01 and PERF-02 sample: n=68 p50=27.73MB p95=29.44MB max=29.50MB
  raw (MB): 18.19 16.38 18.36 18.26 16.93 17.65 19.15 18.18 17.20 16.93 18.37 18.32 18.59 16.64 18.23 18.34 17.32 16.95 19.57 18.32 17.05 16.62 18.20 18.09 18.22 16.79 18.26 18.42 17.15 16.61 18.32 19.43 29.21 28.47 29.24 29.38 27.73 28.23 28.02 28.74 28.57 28.30 29.49 28.68 29.44 29.31 27.83 28.18 27.91 28.54 28.13 28.16 29.28 28.34 29.50 29.27 27.69 28.24 28.05 28.34 27.91 28.29 29.18 29.27 29.22 29.49 28.00 28.23
PERF-06 window started
PERF-06: 0.047 s of processor time in 600.0 s = 0.0078 % of one logical processor
PERF-07 hidden after the idle window: private 22.0 MB, working set 67.4 MB
PERF-07 hidden samples (private MB): 13.5 22.6 22.0 
PERF-05 shortcut created in a watched folder to a published catalog holding it (release indexer): n=32 p50=894.56ms p95=1049.53ms max=1161.22ms
  raw (ms): 791.83 791.91 796.54 788.23 810.81 822.68 839.95 827.93 844.86 800.49 851.90 849.80 872.15 894.56 877.15 890.85 915.41 926.87 908.34 923.70 925.50 944.35 913.97 1003.76 971.25 957.94 993.64 968.25 1049.53 1015.88 1161.22 1021.15
PERF-05 on the real sources: 156 entries at the start
PERF-05 on this machine's real sources (read only) plus a watched temporary folder in the user desktop's place: shortcut created to a published catalog holding it (release indexer): n=32 p50=892.33ms p95=1061.75ms max=1075.66ms
  raw (ms): 785.57 794.00 792.56 797.20 812.56 829.01 812.34 847.91 843.96 857.99 892.24 881.70 892.33 945.91 890.55 931.95 843.95 918.35 923.93 967.70 858.47 948.25 970.49 976.59 1003.94 989.35 1061.75 1011.46 1057.95 1048.08 1044.99 1075.66
done
```

## 2a. PERF-07 hidden: where the memory was, and the fix

The full run before this fix (commit `9437420`) held 37.9 MB private while hidden after use, over the 30 MB
limit.

**How it was measured.** `tests/perf.rs` in `FT_MEASURE_ONLY=MEMSTEPS` mode starts a fresh launcher on the
benchmark data folder and this machine's real sources and samples its private bytes from outside after each
single step. It does so twice: for the plain release build, and for a release build with the test feature (the
probe build), which also answers a `WM_MEMPROBE` message by reading itself from inside
(`crates/ft-launcher-win/src/memprobe.rs`):
- every heap (`HeapSummary`, and `HeapWalk` for the ranges each heap owns);
- every committed region (`VirtualQuery`), as heap, thread stack (an allocation holding a guard page), other
  private allocation, or charged image pages (the writable and copy-on-write pages of a loaded module);
- the thread count and the loaded modules.

The categories add up to within 2 MB of private bytes; the rest is not attributed. At every step the probe
build's private bytes are within 1.5 MB of the plain build's.

**Steps, before the fix (commit `44713f1`: the launcher of `9437420`, plus the probe in test builds only).**
Private bytes in MB. Plain and probe are two separate fresh processes.

| Step | Plain release | Probe build | Inside the probe build | Libraries the step loaded |
| --- | --- | --- | --- | --- |
| 1. started, every source scanned | 16.26 | 15.52 | default heap 12.31 committed, 4.48 in use; 15 threads, stacks 0.41; other private 0.16; images 0.95 | 67 modules at this point |
| 2. first summon | 19.53 | 20.95 | default heap 14.90 committed, 5.84 in use; 20 threads; other private 2.02; images 1.22 | the input method (textinputframework, MetasequoiaImeTsf, CoreMessaging, CoreUIComponents) and the software renderer (d3d11, dxgi, dxcore, D3D10Warp, directxdatabasehelper, dwmapi) |
| 3. one ASCII character typed | 19.89 | 21.26 | default heap 15.11 committed, 5.88 in use | TextShaping |
| 4. one character through the input method | 19.89 | 21.27 | unchanged | none |
| 5. a result list with icons drawn | 26.47 | 27.80 | default heap 15.17 committed, 6.50 in use; 26 threads; other private 8.21 (one block of 6.2 MB) | WindowsCodecs, thumbcache |
| 6. the item menu opened and closed | 26.98 | 27.85 | unchanged | none |
| 7. one launch | 23.48 | 28.72 | default heap 15.98 committed, 6.53 in use | RdpShellExecuteRedirector, edputil, cldapi, Wldp |
| 8. hidden again | 23.70 | 27.08 | default heap 14.29 committed, 6.55 in use; 26 threads, stacks 0.75; other private 8.21; images 1.27 | none |

The ASCII step typed `!`, which the input method in Chinese mode turned into `！`; the input-method step
pressed W and Space, which committed `我`. Neither text matches an entry, so no result list was drawn before
step 5. Loaded modules charge little: 1.27 MB for all 87. The input method, the menu and the launch each cost
under 1 MB.

**What the full sequence leaves (commit `44713f1`).** The probe build after the harness's whole PERF-01 to
PERF-08 sequence, in quick mode (3 samples per timing, all 36 PERF-02 characters), hidden after use:
- private bytes 38.8 MB;
- the default heap: **29.75 MB committed for 8.91 MB in use**;
- 26 threads, stacks 0.85 MB;
- other private allocations 3.74 MB, the largest 1.7 MB and 1.0 MB;
- charged image pages 1.68 MB in 101 modules.

The default heap keeps freed memory committed, and the more the window is used, the more it keeps. That is what
grew the 23.7 MB of the eight steps to 37.9 MB on the full run.

**What was tried.** Each was a change on top of commit `44713f1`, none of them committed, and each was measured
on its own: probe build, the eight steps, private bytes at step 8
("hidden again"), one run each. Repeated runs of the same build differ by up to 0.6 MB.

| Released at hide | Hidden again | Kept |
| --- | --- | --- |
| nothing (reference) | 27.63 MB | |
| the render target only | 27.29 MB | no |
| the whole renderer: render target, text formats, Direct2D and DirectWrite factories | 25.94 MB | no: about 1.5 MB, and recreating it at the next summon raised PERF-02 to a p95 of 55 ms in a quick run |
| the icon pixels | 27.47 MB | no |
| `HeapCompact` on the default heap | 28.79 MB | no |
| `HeapSetInformation(HeapOptimizeResources)` | 25.61 MB | no: 1 to 2 MB at best |
| renderer, icon pixels and heap optimisation together | 24.05 MB | no: 24.3 MB on the full quick sequence, against 28.1 MB without |
| (diagnostic) nothing painted at all | 20.35 MB | |
| (diagnostic) icons never extracted | 25.94 MB | |

The 6.2 MB block of step 5 belongs to the software renderer (Direct2D's WARP rasterizer):
- it does not appear when nothing is painted;
- it stays after every Direct2D object is released, even when the render target is first shrunk to 1 x 1.

No in-process call at hide gives it back. The search's scratch buffers and per-query caches were not a
measurable part: the default heap's memory in use stays between 5 and 9 MB throughout.

**The fix.** What the table shows can be given back is the default heap's freed memory, and no call at hide
returned it. The launcher now runs on the segment heap, which returns freed memory to the system by itself:
- the executable embeds a manifest that asks for it (`src/finaltools.manifest`, embedded by `build.rs`);
- a desktop test checks that the built executable carries it, and fails without the build script;
- nothing is released at hide, and no timer runs.

Results before the fix, on `44713f1` (the eight steps and the quick sequence) and `9437420` (the full runs), and
after it, on `63e6543`:

| Measure | Before (`44713f1`; full runs `9437420`) | After (`63e6543`) |
| --- | --- | --- |
| Eight steps, hidden again: plain release / probe build | 23.70 / 27.08 MB | 23.20 / 23.37 MB |
| Full sequence in quick mode, probe build, hidden after use | 38.84 MB (default heap 29.75 committed, 8.91 in use) | 23.44 MB (default heap 14.21 committed, 8.90 in use) |
| Full measurement run, plain release, hidden after use | 37.9 MB | **23.1 MB** (22.4 MB after the idle window) |
| Full measurement run, shown, maximum | 42.6 MB | 30.3 MB |

Steps after the fix, plain release, in MB: 13.76, 20.30, 16.26, 16.36, 22.80, 22.43, 22.47, 23.20. The segment
heap also gives memory back between steps, which the default heap never did: step 3 is 4 MB below step 2.

## 3. What the catalog held

**The benchmark set.** The search set held the 2,000 benchmark names and the two test items, all of them user
items, which come straight from the user data, plus what this machine's own sources gave.

**This machine's own sources.** The harness scanned them once, read only, with the launcher's own scanner
(`SystemScanner` on `SourceDirs::system()`, the sources the shipped launcher uses), and then ran the launcher's
own indexer on them until every source was scanned. Nothing was created, changed or deleted in any of them.

| Source | Items the scan gave | Catalog entries | Health |
| --- | --- | --- | --- |
| Start menu, user | 56 | 48 | fresh |
| Start menu, common | 80 | 58 | fresh |
| Desktop, user | 29 | 4 | fresh |
| Desktop, common | 14 | 2 | fresh |
| Packaged apps | 48 | 48 | fresh |
| All | 227 | 160 | |

Every source scanned without an error. In the full run on `2e778e3`, the indexer had scanned all five and
published the catalog 226.7 ms after it started (629.6 ms in the run on `ad17a9e`, 238.4 ms in the run on
`63e6543`; how long the first scans of a run take depends on the system's file cache).

The Start menu entries are there: 48 from the user's Start menu and 58 from the common one. A
catalog entry counts under the source of the item it was built from. The catalog holds fewer entries than the
sources hold items because items are filtered (REQ-21, REQ-22) and items with one display name and target are
one entry (REQ-24); most desktop shortcuts duplicate a Start menu one.

**Shortcuts that disagree.** 8 names with one target stand for shortcuts that differ in arguments or start
directory: for example, a browser's Start menu shortcut and its desktop shortcut differ only in an argument
naming where they were started from. That is the seventh entry of `specs/GAPS.md`. Such an entry is built,
shown and searchable like any other. Before commit `0352f2e` the catalog build stopped at the first such pair
and the indexer thread ended, so on this machine the Start menu entries were missing and later changes were not
picked up.

The code owner answered the seventh entry on 2026-12-04 in two parts. Such an entry launches the shortcut of the
first source in the order user Start menu, common Start menu, user desktop, public desktop (`a23e829`); within
that source, the one whose shortcut file path sorts first (`d3df718`). "Open" and "run as administrator" both
use it. On this machine, the full run on `2e778e3` counted the 8 names again: the source order decides 7 of them
and the path order the other 1, whose disagreeing shortcuts are in one source. Nothing stops at a launch any
more.

The measured launcher ran on the same sources. Its log held no scan problem and no caught panic after the
time given in the raw values.

## 4. Vectors of sections 4.1 to 4.11

Where each vector runs. **core**: `crates/ft-launcher-core/tests/vectors.rs`, one test named by the id (`m_01`
for M-01), plus `tests/prefixes.rs` for every prefix of the M, H, R and L queries. **headless**:
`crates/ft-launcher-win/tests/headless.rs`, real files and the real indexer without a window. **desktop**:
`tests/desktop.rs`, the real launcher window driven with injected input. All three suites passed on Rust 1.85.0;
the desktop suite passed ten runs in a row (section 8).

The catalog CAT-A of section 4.1 is built and checked by `cat_a_catalog` (core). `all_spec_vectors_in_one_run` runs every core vector in one go.

| Vector | Core | Headless | Desktop | Ran in | Note |
| --- | --- | --- | --- | --- | --- |
| SRC-01 | `src_01` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-02 | `src_02` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-03 | `src_03` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-04 | `src_04` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-05 | `src_05` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-06 | `src_06` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-07 | `src_07` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-08 | `src_08` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-09 | `src_09` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-10 | `src_10` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-11 | `src_11` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-12 | `src_12` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| SRC-13 | `src_13` | `src13_packaged_calculator_has_name_and_icon` (this machine's applications folder) |  | core, headless |  |
| SRC-14 | `src_14` | `src_vectors_on_real_shortcut_files` |  | core, headless |  |
| M-01 | `m_01`, prefixes |  |  | core |  |
| M-02 | `m_02`, prefixes |  |  | core |  |
| M-03 | `m_03`, prefixes |  |  | core |  |
| M-04 | `m_04`, prefixes |  |  | core |  |
| M-05 | `m_05`, prefixes |  |  | core |  |
| M-06 | `m_06`, prefixes |  |  | core |  |
| M-07 | `m_07`, prefixes |  |  | core |  |
| M-08 | `m_08`, prefixes |  |  | core |  |
| M-09 | `m_09`, prefixes |  |  | core |  |
| M-10 | `m_10`, prefixes |  |  | core |  |
| M-11 | `m_11`, prefixes |  |  | core |  |
| M-12 | `m_12`, prefixes |  |  | core |  |
| M-13 | `m_13`, prefixes |  |  | core |  |
| M-14 | `m_14`, prefixes |  |  | core |  |
| M-15 | `m_15`, prefixes |  |  | core |  |
| M-16 | `m_16`, prefixes |  |  | core |  |
| M-17 | `m_17`, prefixes |  |  | core |  |
| M-18 | `m_18`, prefixes |  |  | core |  |
| M-19 | `m_19`, prefixes |  |  | core |  |
| M-20 | `m_20`, prefixes |  |  | core |  |
| M-21 | `m_21`, prefixes |  |  | core |  |
| M-22 | `m_22`, prefixes |  |  | core |  |
| M-23 | `m_23`, prefixes |  |  | core |  |
| M-24 | `m_24`, prefixes |  |  | core |  |
| M-25 | `m_25`, prefixes |  |  | core |  |
| M-26 | `m_26`, prefixes |  |  | core |  |
| M-27 | `m_27`, prefixes |  |  | core |  |
| H-01 | `h_01`, prefixes |  |  | core |  |
| H-02 | `h_02`, prefixes |  |  | core |  |
| H-03 | `h_03`, prefixes |  |  | core |  |
| H-04 | `h_04`, prefixes |  |  | core |  |
| H-05 | `h_05`, prefixes |  |  | core |  |
| H-06 | `h_06`, prefixes |  |  | core |  |
| R-01 | `r_01`, prefixes |  |  | core |  |
| R-02 | `r_02`, prefixes |  |  | core |  |
| R-03 | `r_03`, prefixes |  |  | core |  |
| R-04 | `r_04`, prefixes |  |  | core |  |
| R-05 | `r_05`, prefixes |  |  | core |  |
| R-06 | `r_06`, prefixes |  |  | core |  |
| R-07 | `r_07`, prefixes |  |  | core |  |
| R-08 | `r_08`, prefixes |  |  | core |  |
| R-09 | `r_09`, prefixes |  |  | core |  |
| P-01 | `p_01` |  |  | core |  |
| P-02 | `p_02` |  |  | core |  |
| P-03 | `p_03` |  |  | core |  |
| P-04 | `p_04` |  |  | core |  |
| P-05 | `p_05` |  |  | core |  |
| P-06 | `p_06` |  |  | core |  |
| P-07 | `p_07` |  |  | core |  |
| P-08 | `p_08` |  |  | core |  |
| P-09 | `p_09` |  | `l02_alias_through_the_menu_survives_a_restart_with_pins` | core, desktop |  |
| P-10 | `p_10` |  |  | core |  |
| P-11 | `p_11` |  |  | core |  |
| K-01 | `k_01` |  |  | core |  |
| K-02 | `k_02` |  |  | core |  |
| K-03 | `k_03` |  |  | core |  |
| K-04 | `k_04` |  |  | core |  |
| K-05 | `k_05` |  |  | core |  |
| K-06 | `k_06` |  | `o01_enter_opens_an_app_that_comes_to_the_front` | core, desktop |  |
| K-07 |  |  |  | not run | The layout is a single column (declared in the design), so these multi-column vectors do not apply. |
| K-08 |  |  |  | not run | The layout is a single column (declared in the design), so these multi-column vectors do not apply. |
| K-09 |  |  |  | not run | The layout is a single column (declared in the design), so these multi-column vectors do not apply. |
| K-10 |  |  |  | not run | The layout is a single column (declared in the design), so these multi-column vectors do not apply. |
| S-01 | `s_01` |  | `s01_s02_summon_takes_the_first_keys_and_toggles_back` | core, desktop | The first character is sent 0 ms after the chord is released; it must reach the launcher and not the editor. |
| S-02 | `s_02` |  | `s01_s02_summon_takes_the_first_keys_and_toggles_back` | core, desktop |  |
| S-03 | `s_03` |  | `s03_s04_escape_clears_then_hides` | core, desktop |  |
| S-04 | `s_04` |  | `s03_s04_escape_clears_then_hides` | core, desktop |  |
| S-05 | `s_05` |  | `s05_a_click_elsewhere_hides` | core, desktop | The click lands on another application's window (the editor probe), a substitute for blank desktop: tests click only windows of processes they started, and a desktop spot cannot be proved free of icons without touching the operator's desktop. |
| S-06 | `s_06` |  | `s06_s07_input_retention_never_and_immediately` | core, desktop |  |
| S-07 | `s_07` |  | `s06_s07_input_retention_never_and_immediately` | core, desktop |  |
| S-08 | `s_08` |  | `s08_second_start_summons_the_first` | core, desktop | A second start that cannot hand over is tested too: it shows the reason and exits with code 4. A second start finds the first window only once its hotkey is registered (U-05). |
| S-09 | `s_09` |  | `s09_a_taken_hotkey_is_reported` | core, desktop | The notice window is checked on screen. |
| S-10 |  |  | `s10_no_taskbar_button_and_no_alt_tab_entry` | desktop | The test checks the window styles that decide it (tool window, no app-window style); looking at the taskbar and the Alt+Tab list is in section 5. |
| S-11 | `s_11` |  | `s11_enter_while_composing_commits_and_opens_nothing` | core, desktop | Needs the Chinese input method in Chinese mode for new windows, as on this machine. |
| D-01 | `d_01` |  | `d01_pointer_monitor_placement` | core, desktop |  |
| D-02 | `d_02` |  |  | core; desktop not run | Needs a second monitor (LAYOUT-1); this machine has one. Steps in section 5. |
| D-03 | `d_03` |  |  | core; desktop not run | Needs a second monitor (LAYOUT-1); this machine has one. Steps in section 5. |
| D-04 | `d_04` |  |  | core; desktop not run | Needs a second monitor (LAYOUT-1); this machine has one. Steps in section 5. |
| D-05 | `d_05` |  |  | core; desktop not run | Needs a second monitor (LAYOUT-1); this machine has one. Steps in section 5. |
| D-06 | `d_06` |  | `d06_remembered_position_after_a_drag` | core, desktop | The desktop part drags within the only monitor; the drop on M2 is not run (one monitor). |
| D-07 | `d_07` |  |  | core; desktop not run | Needs unplugging a monitor. Steps in section 5. |
| D-08 | `d_08` |  |  | core; desktop not run | Needs a second monitor. Steps in section 5. |
| D-09 | `d_09` |  |  | core; desktop not run | Needs changing the display scale of the operator's system. Steps in section 5. |
| D-10 | `d_10` |  |  | core; desktop not run | Needs moving the operator's taskbar. Steps in section 5. |
| D-11 | `d_11` |  |  | core; desktop not run | Needs a second monitor. Steps in section 5. |
| O-01 | `o_01` |  | `o01_enter_opens_an_app_that_comes_to_the_front` | core, desktop | Fails if hiding takes longer than the PERF-03 limit. |
| O-02 | `o_02` |  |  | core; desktop not run | Opening a document starts the operator's default program for it in a process the test did not start, so the test could not close it as its own. Steps in section 5. |
| O-03 | `o_03` |  | `o03_a_user_folder_opens_in_the_file_manager` | core, desktop | The file manager window is found by its folder's full path and closed only if the test opened it. |
| O-04 | `o_04` |  |  | core; desktop not run | The packaged app is started by the system's activation manager in a process the test did not start, so the test could not close it as its own. Steps in section 5. |
| O-05 | `o_05` | `launching_what_is_gone_fails` | `o05_a_missing_target_fails_visibly_and_records_nothing` | core, headless, desktop | The notice window is checked on screen. |
| O-06 | `o_06` |  |  | core; desktop not run | Needs the system's consent prompt, which tests must not trigger. Steps in section 5. |
| O-07 | `o_07` |  |  | core; desktop not run | As O-06. |
| O-08 | `o_08` |  | `o08_open_location_through_the_menu` | core, desktop | The selection is read through the shell's window list and the folder view of the new window, matched by full path: exactly the target file is selected. |
| O-09 | `o_09` |  | `o09_packaged_app_menu_has_no_open_location` | core, desktop | Reads this machine's applications folder (Calculator). |
| O-10 | `o_10` | `a_shortcut_keeps_its_arguments_and_start_directory` | `o10_shortcut_arguments_and_start_directory` | core, headless, desktop |  |
| O-11 | `o_11` |  | `o11_user_executable_starts_in_its_folder` | core, desktop |  |
| L-01 | `l_01`, prefixes |  |  | core |  |
| L-02 | `l_02` |  | `l02_alias_through_the_menu_survives_a_restart_with_pins` | core, desktop |  |
| L-03 | `l_03` |  | `l02_alias_through_the_menu_survives_a_restart_with_pins` | core, desktop |  |
| L-04 | `l_04` |  | `l04_l05_broken_user_item_is_marked_and_removed_through_the_menu` | core, desktop |  |
| L-05 | `l_05` |  | `l04_l05_broken_user_item_is_marked_and_removed_through_the_menu` | core, desktop |  |
| L-06 | `l_06` |  | `l02_alias_through_the_menu_survives_a_restart_with_pins` | core, desktop |  |
| L-07 | `l_07` |  | `l07_search_local_apps_off_through_the_settings_file` | core, desktop | The switch is turned off by writing the settings file while the launcher runs. |
| U-01 | `u_01` | `indexer_refreshes_within_the_bound_and_keeps_a_failed_source` |  | core, headless | Temporary source folders, never the real Start menu. |
| U-02 | `u_02` | `indexer_refreshes_within_the_bound_and_keeps_a_failed_source` |  | core, headless | As U-01. |
| U-03 | `u_03` |  |  | core; desktop not run | Needs installing a packaged app (and developer mode for a test package). Steps in section 5. |
| U-04 | `u_04` | `indexer_refreshes_within_the_bound_and_keeps_a_failed_source`, `a_failed_scan_keeps_the_last_good_items` |  | core, headless |  |
| U-05 | `u_05` | `indexer_refreshes_within_the_bound_and_keeps_a_failed_source` | `u05_summon_and_type_right_after_start`, `the_window_is_found_only_once_its_hotkey_is_registered` | core, headless, desktop | The test presses the hotkey once, as soon as the window can be found. It failed in three of five suite runs before the fix: the window could be found before its hotkey was registered. The launcher now names its window only after the registration; the second test checks that order over five starts. |

## 4a. Vectors of sections 4.12 and 4.13 (spec final v2)

Spec final v2 added these vectors. Each has a core test named by its id in `crates/ft-launcher-core/tests/vectors.rs`
(`x_01` for X-01, `n_02a` for N-02a). CAT-C and the three tables of 4.12 are read from the spec text, as CAT-A and the M and H
tables are; `every_section_4_12_row_has_a_test` and `every_section_4_13_vector_has_a_test` check every id
against the spec. "Before" names a test that already had the same input and expectation before these
vectors (the same query on the same name, or the same steps); "no" means none did. Every one of them passed on
the code as merged (`1cd74b1`) and passes after `1e1ea28`. The differences found (section 10) came from
reading the requirements, not from these vectors.

| Vector | Query | Expected | Core test | Before | Result |
| --- | --- | --- | --- | --- | --- |
| X-01 | `lvse` | C01 | `x_01` | no | pass |
| X-02 | `luse` | C01 | `x_02` | no | pass |
| X-03 | `lüse` | C01 | `x_03` | no | pass |
| X-04 | `lsxzq` | C01 | `x_04` | no | pass |
| X-05 | `jujia` | C02 | `x_05` | no | pass |
| X-06 | `jvjia` | not C02 | `x_06` | no | pass |
| X-07 | `w1p` | C03 | `x_07` | `a_digit_run_is_a_word` (answers.rs): `w1p` on Win10Pro | pass |
| X-08 | `wp` | not C03 | `x_08` | `a_digit_run_is_a_word` (answers.rs), `combinations_no_requirement_states_do_not_match` (forms.rs): `wp` on Win10Pro | pass |
| X-09 | `2g` | C04 | `x_09` | `a_digit_run_is_a_word` (answers.rs), `stated_forms_match` (forms.rs): `2g` on 2048 Game | pass |
| X-10 | `mah` | C05 | `x_10` | no | pass |
| X-11 | `mahd` | not C05 | `x_11` | no | pass |
| X-12 | `qqyy2024` | C06 | `x_12` | no | pass |
| X-13 | `wxwyb` | C07, not C14 | `x_13` | no | pass |
| X-14 | `weixinwangyeban` | C07 | `x_14` | no | pass |
| X-15 | `ot` | not C08 | `x_15` | no | pass |
| X-16 | `office` | C08 | `x_16` | no | pass |
| X-17 | `ct` | not C09 | `x_17` | no | pass |
| X-18 | `cr` | C09 | `x_18` | no | pass |
| X-19 | `np` | not C10 | `x_19` | no | pass |
| X-20 | `note` | C10 | `x_20` | no | pass |
| X-21 | `bq` | not C11 | `x_21` | no | pass |
| X-22 | `bianqian` | not C11 | `x_22` | no | pass |
| X-23 | `便签` | C11 | `x_23` | no | pass |
| X-24 | `yy` | not C06, C12 | `x_24` | no | pass |
| X-25 | `yinyue` | not C06, C12 | `x_25` | no | pass |
| X-26 | `音乐` | C06, C12 | `x_26` | no | pass |
| X-27 | `xing` | C18 | `x_27` | no | pass |
| X-28 | `weixin` | C13 before C14 | `x_28` | no | pass |
| X-29 | `googlechrome` | C15 before C16 | `x_29` | no | pass |
| X-30 | `hang` | C17 before C18 | `x_30` | no | pass |
| X-31 | `yy` (CAT-A) | not A02, A10 | `x_31` | `initials_and_readings_do_not_start_later_through_the_session` (start_rule.rs) | pass |
| X-32 | `yinyue` (CAT-A) | not A02, A10 | `x_32` | no | pass |
| X-33 | `sc` (CAT-A) | not A03 | `x_33` | `initials_and_readings_do_not_start_later_through_the_session` (start_rule.rs) | pass |
| X-34 | `vs2` (CAT-A) | A04, not A03 | `x_34` | no | pass |

X-30's premise holds: the reading data (pinyin-data 0.15.0, design section 3) lists xing first for 行; `x_30`
checks it before the order.

| Vector | Core test | Before | Headless | Desktop | Result |
| --- | --- | --- | --- | --- | --- |
| N-01 | `n_01` | no (`local_apps_off_hides_their_pins_and_recents_and_keeps_them` is the same rule on other entries) | | | pass |
| N-02a | `n_02a` | no (`disagreeing_shortcuts_launch_the_one_of_the_first_source` differs in arguments or in start directory, not both) | `n02_merged_shortcuts_on_real_files` | `n02a_merged_shortcuts_start_with_the_first_sources_arguments` | pass |
| N-02b | `n_02b` | yes: `disagreeing_shortcuts_launch_the_one_of_the_first_source` (common menu before user desktop, arguments differing) | `n02_merged_shortcuts_on_real_files` | | pass |
| N-02c | `n_02c` | yes: the same test (user desktop before public desktop) | `n02_merged_shortcuts_on_real_files` | | pass |
| N-02d | `n_02d` | no (`disagreeing_shortcuts_in_one_source_launch_the_one_whose_path_sorts_first` has other paths and no rescan or restart) | `n02_merged_shortcuts_on_real_files` | | pass |
| N-03a | `n_03a` | yes: `com_bat_and_cmd_are_handled_as_executables` (a shortcut to `C:\Tools\run.bat`) | `n03_executable_entries_from_real_shortcuts` | `n03_item_menus_offer_run_as_administrator_for_executables_only` | pass |
| N-03b | `n_03b` | no (`.com` and `.BAT` were tested, not `.COM`) | `n03_executable_entries_from_real_shortcuts` with `OLD.CMD`: this machine's shell link object refuses to save a shortcut to any `.com` target | | pass |
| N-03c | `n_03c` | no (`D:\Tools\build.cmd`) | | `n03_item_menus_offer_run_as_administrator_for_executables_only` | pass |
| N-03d | `n_03d` | no (`D:\Tools\build.cmd`) | | `n03d_a_cmd_user_item_starts_in_its_folder` | pass |
| N-03e | `n_03e` | yes, desktop: `o09_packaged_app_menu_has_no_open_location` reads Calculator's real menu | | `o09_packaged_app_menu_has_no_open_location` | pass |
| N-03f | `n_03f` | yes: `a_protocol_entry_has_no_open_location_and_the_rest_of_its_menu_works` (SRC-07's entry) | the protocol entry in `n03_executable_entries_from_real_shortcuts` | `n03_item_menus_offer_run_as_administrator_for_executables_only` | pass |
| N-03g | `n_03g` | no | | `n03_item_menus_offer_run_as_administrator_for_executables_only` | pass |
| N-04 | `n_04` | no (`remembered_mode_before_any_drag_centres_on_the_primary_monitor` has no change of primary monitor and no restart) | | needs a person (section 5) | pass (core) |
| N-05 | `n_05` | no (`removal_deletes_aliases_and_history_and_adding_back_is_a_new_entry` is the same rule on other names) | | | pass |
| N-06 | `n_06`, with its control run | no (`an_old_launch_outcome_teaches_nothing_to_the_same_path_added_back` has one launch outstanding) | | | pass |

N-04 runs in the core on LAYOUT-1: summoned with the pointer on M1 and then M2, then M2 made the primary
monitor while running (the layout's coordinates shifted so that the new primary is at the origin, as Windows
does), then both stores written and read back into a new session with M1 primary again, then a drag, then a
second restart. N-06 opens X K times without finishing any, removes and adds it back, then finishes all K;
the control run does the same without the removal.

## 4b. Vectors of section 4.14 (spec final v3)

Spec final v3 (PR #7, `db5fc45`) added section 4.14: the catalog CAT-E and the vectors Y-01 to Y-20, for
REQ-89 to REQ-91. Each has a core test named by its id in `crates/ft-launcher-core/tests/vectors.rs` (`y_01` for
Y-01). CAT-E and both tables are read from the spec text, as CAT-C and the X tables are:
`every_section_4_14_row_has_a_test` checks every id against the spec. `cat_e_holds_the_characters_section_4_14_names`
checks that the parsed names hold what the spec writes as JSON escapes: the Kelvin sign U+212A in E07 and the
long s U+017F in E08. It also checks that every letter of E04 is full-width. Y-20 asserts the marked positions
and that `!?` is not marked. "Before" names a test that already had the same input and expectation.

Every vector passed on this branch's code as it stood after the merge of `main` (`a40c9dd`), before any change;
reading REQ-89 to REQ-91 and the amended REQ-81 and REQ-86 found no difference either (section 11). Run on
the matcher of PR #5 (`1c51e4c`, before this pull request's changes), Y-09, Y-16, Y-19 and Y-20 fail, so the
vectors exercise the answers.

| Vector | Query | Expected | Core test | Before | Result before any fix | On PR #5's matcher (`1c51e4c`) |
| --- | --- | --- | --- | --- | --- | --- |
| Y-01 | `officezs` | E01 | `y_01` | no; the same input in `gap_15_a_run_of_marks_between_units_is_passed_over_or_typed_whole` (answers.rs) | pass | pass |
| Y-02 | `office··zs` | E01 | `y_02` | `gap_15_…` (answers.rs), `stated_forms_match` (forms.rs) | pass | pass |
| Y-03 | `office·zs` | not E01 | `y_03` | `gap_15_…` (answers.rs), `combinations_no_requirement_states_do_not_match` (forms.rs) | pass | pass |
| Y-04 | `office··zhushou` | E01 | `y_04` | no | pass | pass |
| Y-05 | `foobarzs` | E02 | `y_05` | no | pass | pass |
| Y-06 | `foo·barzs` | E02 | `y_06` | no | pass | pass |
| Y-07 | `foobar-zs` | E02 | `y_07` | no | pass | pass |
| Y-08 | `foo·bar-zs` | E02 | `y_08` | no | pass | pass |
| Y-09 | `qqyy` | E03, E05, E06 | `y_09` | `gap_16_…` (answers.rs) for E03 and E05 | pass | fail |
| Y-10 | `qqyy!?` | E03, not E05, E06 | `y_10` | `gap_16_…` (answers.rs) for E03 | pass | pass |
| Y-11 | `qqyy!` | not E03 | `y_11` | `gap_16_…` (answers.rs), `combinations_…` (forms.rs) | pass | pass |
| Y-12 | `qqyy?` | not E03 | `y_12` | `gap_16_…` (answers.rs), `combinations_…` (forms.rs) | pass | pass |
| Y-13 | `qqyyé` | E05, not E03 | `y_13` | `gap_16_…` (answers.rs) for E05 | pass | pass |
| Y-14 | `qqy` | E06, not E03, E05 | `y_14` | no (the same on QQ音乐! in forms.rs) | pass | pass |
| Y-15 | `officewd` | E04, not E01 | `y_15` | no | pass | pass |
| Y-16 | `kxgj` | not E07 | `y_16` | no (`kyy` on the Kelvin sign and 音乐 in `gap_17_…`) | pass | fail |
| Y-17 | `mt` | not E08 | `y_17` | no | pass | pass |
| Y-18 | `mi` | E08 | `y_18` | no | pass | pass |
| Y-19 | `qqyy` | E06 before E03 | `y_19` | no | pass | fail |
| Y-20 | `qqyy` | E03 marks QQ, 音, 乐, not `!?` | `y_20` | `gap_16_…` (answers.rs): `qqyy` on QQ音乐!? marks the first four characters | pass | fail |

## 5. Checks that need a person

These are not automated: they need a second or third monitor, a change to the operator's system, or the
system's consent prompt, which tests must not trigger. Their decision logic is covered by the core tests named
in section 4. Each starts from the launcher running with its default data folder; where Alt+Space is taken by
another program, set another hotkey in `settings.json` in the data folder first (it applies while running).

Setup for the monitor checks: arrange the monitors as LAYOUT-1 (M1 primary 1920 x 1080 at 100 % with the
taskbar at the bottom; M2 to its right, 2560 x 1440 at 150 %; M3 to its left, portrait 1080 x 1920 at 125 %),
or as close as the hardware allows. "Summon" means pressing the hotkey; "W" is 640.

| Check | Steps | Pass when |
| --- | --- | --- |
| D-02 | Summon position "monitor under the pointer". Put the pointer on M2, summon. | The window is on M2, fully inside its work area, centred, 960 px wide, text sharp. |
| D-03 | Pointer on M3, summon. | The window is on M3, fully visible, centred; narrower than 800 px only if the work area is narrower. |
| D-04 | Summon position "primary monitor". Pointer on M2, summon. | The window is on M1, centred in its work area. |
| D-05 | Summon position "monitor of the foreground window". Click a window on M2, put the pointer on M1, summon. | The window is on M2. |
| D-07 | Summon position "remember position". Drag the window to a non-centred spot on M2, hide, unplug M2, summon. | The window is centred on M1 and fully visible; dragging it and summoning again shows it at the new spot. |
| D-08 | Monitor under the pointer. Summon on M1, hide, move the pointer to M2, summon. | On M2, 960 px wide, nothing cut off, no leftover image on M1. |
| D-09 | Pointer on M1, summon and hide. While the launcher runs, change M1's scale from 100 % to 175 %. Summon. | 1,120 px wide, without a restart. |
| D-10 | Pointer on M1. Move M1's taskbar to the left. Summon. | The window does not overlap the taskbar and is centred in the work area. |
| D-11 | Summon on M1, drag the window across the border onto M2. | Once across, the window takes M2's 150 % size and its contents stay in place. |
| O-02 | Add `D:\资料\报告 2026.txt` (or any text file whose path has Chinese and a space) as a user file. Search `报告`, press Enter. | The file opens in its default program. |
| O-04 | Search a packaged app (for example the calculator), press Enter. | The app starts and comes to the front. |
| O-06 | On a shortcut to an executable, open the item menu, choose 以管理员身份运行, answer 是 in the system's prompt. | The app runs elevated (Task Manager, "Elevated" column: Yes). |
| O-07 | As O-06, answer 否. | Nothing starts and no error is shown. |
| U-03 | Install any packaged app that appears in the system's "All apps" list (from the Store, for example). | Within 10 seconds of the installation finishing, with the window shown or summoned, it can be found by name. |
| S-05 | Summon, then click an empty spot of the desktop with no icon under it. | The window hides. |
| S-10 | Summon, look at the taskbar, then press Alt+Tab. | No taskbar button for the launcher and no entry in the Alt+Tab list. |
| PERF-04 | Restart the machine with the launcher set to start with the system; as soon as the desktop appears, press the hotkey and type. | The window shows and takes the typing within 1 second of the launcher's start (the launcher's log has its start time). |
| N-04 | Start from a fresh data folder (no `user-data.json`), summon position "remember position", LAYOUT-1. 1: pointer on M1, summon. 2: hide, pointer on M2, summon. 3: hide, make M2 the primary monitor (Settings, Display, "Make this my main display"), summon. 4: quit the launcher, make M1 the primary monitor again with M2 still connected, start the launcher, summon. 5: drag the window to a spot of M1 where it is fully visible and not centred, release, hide, summon. 6: quit, start, summon. | 1: on M1, where "primary monitor" mode puts it. 2: the same place. 3: on M2, where "primary monitor" mode puts it. 4: on M1 at the place of step 1, not that of step 3. 5 and 6: at the release point. |
| N-03b | Make a shortcut in the Start menu folder to a file named `OLD.COM` (this machine's shell link object refused to save one, so this was not run here), open its item menu. | The menu has 以管理员身份运行. |

## 6. Open questions in `specs/GAPS.md`

**Spec final v2.** PR #4, merged to `main` as `a548c3d` on 2026-12-04, amended the spec with REQ-78 to REQ-88
and marked all fourteen entries `Status: resolved`, each with the requirement that answers it (the last column
below). The gap gate now passes: `specs/GAPS.md has 0 open and 14 resolved entries`. The paragraph below and
the table describe the state before that amendment; section 10 has what changed.

The code owner answered every entry. The code follows every answer and has no stop left: no marker is left
outside `specs/`, and the local gap gate fails only on the fourteen entries that are still `Status: open` in
the file, which changes only with the spec. Each answer was implemented in its own commit, which removed the
stop, its marker and its marker test, made the answer the rule and added tests that pin it.

| Entry | Subject | Answer, as built | Answered | Commit | Requirement (final v2) |
| --- | --- | --- | --- | --- | --- |
| 1st | Common reading of a multi-reading character inside a word | The first listed reading, except in the word table | 2026-12-03 | `9eb65be` | REQ-84 |
| 2nd | ASCII spelling of ü in a reading | `v` or `u`, and `ü` itself; readings written with `u` unchanged | 2026-12-04 | `b80b571` | REQ-85 |
| 3rd | Whether a case or letter-digit change starts an English word | Lower to upper, and letter to digit either way, start a word; upper to upper does not | 2026-12-04 | `ee4ae38` | REQ-81 |
| 4th | Whether initials or readings may start after the beginning of the name | From the start only | 2026-12-03 | `fddfac0` | REQ-82 |
| 5th | Pinned and recent system entries while "search local apps" is off | Hidden, records kept, shown again in the same order when turned on | 2026-12-04 | `e089016` | REQ-87 |
| 6th | Level of a whole-name match through removed spaces or readings | The prefix level | 2026-12-04 | `ddf529f` | REQ-86 |
| 7th | Launch of one entry whose shortcuts (same name and target) disagree on arguments or start directory | The first source's shortcut (user Start menu, common Start menu, user desktop, public desktop); within one source, the one whose shortcut path sorts first | 2026-12-04 | `a23e829`, `d3df718` | REQ-79 |
| 8th | `.com`, `.bat` and `.cmd` targets and "run as administrator" | They count | 2026-12-03 | `e23c5b7` | REQ-88 |
| 9th | Remember-position mode before any drag | Centred on the primary work area as it is at each summon, nothing written; the first drag writes the first position; WIN-07 only for a remembered position | 2026-12-03; writing nothing before the first drag is the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | `c9e6045`, `67e6f74` | REQ-78 |
| 10th | "Open location" for a protocol entry | Not offered; the rest of the menu works | 2026-12-04 | `883f82a` | REQ-76 |
| 11th | Aliases and history of a removed user item that is added back | Removal deletes them; adding back is a new entry; a launch of the removed one that finishes later teaches the new one nothing | 2026-12-04; the late launch is the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | `f7cc145`, `b184941` | REQ-80 |
| 12th | Start directory of a `.com`, `.bat` or `.cmd` user item | Its own folder | 2026-12-03 | `e23c5b7` | REQ-73 |
| 13th | Whether a digit run in a name is English text | It is a word: first digit as initial (REQ-43), as written in a mixed form (REQ-46). Digits are 0 to 9 and English letters A to Z after folding | 2026-12-04; digits 0 to 9 and letters A to Z are the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | `55e3223`, `df075e8` | REQ-81 |
| 14th | Whether initials or readings may pass over other text | Over Unicode punctuation, white space and symbols between the units used, and over nothing else | 2026-12-04; which characters are passed over, and that every other one stops a match, is the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | `904bf8e`, `df075e8` | REQ-83 |

`ad17a9e` removed what only the stops needed: the unresolved view and the unresolved launch notice with their
texts, the session's containment of markers, and the example that measured unresolved shares. The per-job
panic containment of the Windows side stays (design section 5).

**The lead's rulings on the third review.** The lead ruled on four details the answers left open, applying the
code owner's answers and the code owner's principle that what no requirement states does not match: which
letters are English (A to Z) and which digits count (0 to 9), which characters initials and readings pass over
and that every other character stops them, that nothing is written before the first drag, and that a late
launch teaches a re-added item nothing. The code owner confirmed all of them on 2026-12-04 ("三項都同意，維持現況":
agrees with all three, keep them as they are); they stay the lead's rulings, now confirmed. Each has its commit above and a test that fails without it: `an_old_launch_outcome_teaches_nothing_to_the_same_path_added_back`
and `remembered_mode_before_any_drag_centres_on_the_primary_monitor` in `tests/session_rules.rs`,
`character_classes_after_folding` in `tests/forms.rs` (13 of its 15 rejected inputs matched before; the other
two were already rejected and stay as controls). The classes are in design section 3; `ct` does not find
Café Tools while `caf` does.

**The third review's other findings.** Searching no longer rebuilds anything per keystroke: every form walks
the indexed name in place, and a search allocates only the highlights of a match it returns (`4b7582d`);
`tests/no_rebuild.rs` counts allocations, 0 for 15,000 misses where the earlier code made 172,000. Nothing new
is stored per name: a name's index stays 88 bytes, the one added flag sits in padding (`817dee5`), and PERF-07
hidden is 22.6 MB after use (section 2). The mixed form shares the reachable query positions of all its starts,
so its work grows with name length times query length times the longest syllable; `tests/cost.rs` counts its
steps at two sizes (doubling both grows them 3.9 times, where the earlier scheme grew 7 to 7.7 times) and
checks that a one-letter query that matches nothing takes as many steps on long names as on short ones and at
most four per name (8,000 steps for 4,000 names). R-09 now has a case where the
common-reading order and the lexical order differ (`9a865a4`,
`common_readings_come_first_where_the_name_order_differs`); it fails if the reading cost is left out of the
ranking.

**Details the answers did not give, and what the code does.** Each is stated in design.md.
- Fifth entry: the display limits apply after the hiding, to what is shown.
- Seventh entry, same source: "sorts first" compares the shortcut file paths as the catalog compares paths for
  identity (`PathKey`: separators unified, letters upper-cased), as strings, ascending. The code owner said
  this detail is the implementer's.
- Thirteenth entry: a name that starts with a digit run starts with an English word, so `2g` matches 2048 Game
  through word initials.
- Fourteenth entry: no case at the start of a name needed a decision beyond the two answers. A name that
  begins with a symbol is still not reached by skipping it.
- Sixth entry: every name is matched once. The readings and mixed forms no longer prefer a way through the
  whole name in full readings. They report the fewest uncommon readings that any way needs. That preference
  existed only to tell whether such a match might be exact.

## 7. Forms and prefix holes

**Forms.** An entry matches only through a form a requirement states; each form is tried on its own
(`crates/ft-launcher-core/tests/forms.rs`, and `tests/answers.rs` for the answers of 2026-12-04).

| Form | Example | Requirement | Kept |
| --- | --- | --- | --- |
| Q is a contiguous part of N, both folded, white space removed from both; anywhere in N | `chrome` on Google Chrome, `studio c` on Visual Studio Code, `notepad++` | REQ-41, REQ-42, REQ-48, REQ-49 | kept |
| Q is a prefix of the initials of N's English words, N starting with an English word; a word starts after a non-letter-or-digit, at a lower-to-upper change and at a letter-digit change; a digit run is a word | `vsc`, `vs` on Visual Studio Code; `fbb` on Foo (Beta) Bar; `cb` on CodeBlocks; `vs2` on Visual Studio 2022; `2g` on 2048 Game | REQ-43 (third and thirteenth entries) | kept |
| Q is a prefix of the full readings of N's Han characters written together, N starting with a Han character, any reading per character, ü typed as `v`, `u` or `ü` | `weix`, `weixin` on 微信; `wangyiyunyinle`; `lvse`, `luse` on 绿色 | REQ-44, REQ-47 (second entry) | kept |
| Q is a prefix of the reading initials of N's Han characters, N starting with a Han character | `wx` on 微信, `wyy` on 网易云音乐 | REQ-45 | kept |
| The three forms above passing over punctuation, symbols and white space that stand between the words or Han characters they use | `wxw` on 微信·网页版, 微信-网页版, 微信_网页版, 微信 网页版, 微信，网页版; `fb` on Foo·Bar, Foo-Bar, Foo_Bar, Foo，Bar | REQ-43 to REQ-45 (fourteenth entry) | kept |
| Literal text of the names the new rows below remove: any character matches itself | `caf`, `é t` on Café Tools; `½ t` on Office ½ Tools; `ж音` on Ж音乐; `信½` on 微信½; `微` U+0301 on 微 U+0301 信 | REQ-42, REQ-48, REQ-49 | kept |
| Q is the whole of a name with Han and English text: each Han run as its full readings or as its reading initials, the other text (letters and digits) as written, in N's order | `qqyy`, `qqyinyue` on QQ音乐; `wx2`, `weixin2` on 微信2 | REQ-46 (thirteenth entry for digits) | kept |
| Initials or readings passing over, or a name starting with, a character that is neither a word or Han character nor punctuation, a symbol or white space | `wx`, `weixin` on 微 U+0301 信 and 微 U+200B 信; `o½t` on Office ½ Tools; `t٣b` on Tool ٣ Box; `ct` on Café Tools; `ét` on Ébène Tools; `½tb` on ½ Tools Box | none (the lead's ruling on the third review, about the 13th and 14th entries; confirmed by the code owner on 2026-12-04) | removed |
| A mixed form for a name whose only non-Han text is not English letters or digits | `жyy` on Ж音乐; `wx½` on 微信½ | none: REQ-46 names English text, and English letters are A to Z by the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | removed |
| Literal text continuing after word initials | `vcod` on Visual Code, `visualsc` | none | removed |
| A symbol as a word initial; initials or readings starting after the beginning of N | `+b`, `+fb`, `fb` on +foo Bar; `yy` on QQ音乐; `sc` on Visual Studio Code; `wx` on ·微信 | none (the fourth entry: from the start only) | removed |
| Initials or readings passing over a letter, a digit or a Han character | `wxb` on 微信PC版; `qp` on QQ音乐 Player; `wp` on Win10Pro | none (the fourteenth entry) | removed |
| Upper case after upper case as a word start | `xh` on XMLHttpRequest | none (the third entry) | removed |
| More than the first digit of a digit word as its initial | `vs20` on Visual Studio 2022 | none (the thirteenth entry) | removed |
| Full readings and initials mixed inside one Han run | `wxin` on 微信, `wangyy` on 网易云音乐 | none | removed |
| A Han character as written together with readings | `微x` on 微信 | none | removed |
| A prefix of a mixed form | `qqy`, `qqyin` on QQ音乐 | none: REQ-46 has no prefix clause | removed |
| English word initials inside a mixed form | `vsdm` on Visual Studio 代码 | none: REQ-46 gives English text as written | removed |
| Reordered input | `xw` on 微信 | REQ-50 | never matched |

**Prefix holes.** `tests/prefixes.rs` types every prefix of every M, H, R and L query. Prefixes that are not a
stated form find nothing: `qqy` (M-20, H-05), and `qqy`, `qqyi`, `qqyin`, `qqyiny`, `qqyinyu` (M-21), on
QQ音乐. These are the same seven as before the answers of 2026-12-04, which close none of them: the holes come
from REQ-46 having no prefix clause, and no answer was about that. The test lists them and fails if any other
prefix finds nothing.

**Unresolved shares.** None any more: no input can reach a stop, so the example that measured the shares was
removed with the stops.

## 7a. The desktop suite's intermittent failure

**What was seen.** The desktop suite failed now and then, always on the first run of a series: in the
coordinator's run, O-05 stopped at the kit's wait "summoned: not reached within 5s" and the run took 44 s
against 32 to 35 s for the others; in this task's first series on `ad17a9e`, run 1 had five failures (under "Earlier
failures" below).

**Reproduction.** Every run below kept its full log. The launcher's trace (show, hide, hotkey received,
deactivated) and the kit's timeline were added for these runs; section 8 says what stays in the release build.

| Condition | Runs | Failed | Rate |
| --- | --- | --- | --- |
| O-05 alone | 100 | 0 | 0 % |
| The whole suite, first run after a fresh build of the test target | 6 | 0 | 0 % |
| The whole suite, first run after `cargo clean` of both crates | 8 | 0 | 0 % |
| The whole suite, first run after the display had turned off | 3 | 0 | 0 % |
| The whole suite under processor load (20 busy threads) | 5 | 0 | 0 % |
| O-05 under processor load, before the trace | 100 | 2, both at the kit's check "the editor probe in front" | 2 % |
| O-05 under processor load, with the trace | 200 | 0 | 0 % |
| The whole suite, a series nobody else used the desk during | 5 | 0 | 0 % |
| The whole suite, started while a person was using the desk | 3 | 2, each at "the editor probe in front" | 67 % |
| O-05 with a second process moving the pointer over another window, kit of `9261192` | 30 | 30, each at "the editor probe in front" | 100 % |

Processor load, a fresh build and the first run of a series did not reproduce it. A person's input did. The
kit's timeline of the two failures in the third last row shows the same sequence: the kit put the pointer on the
editor probe at (392, 326) with `SetCursorPos`, the person moved the pointer in the 35 ms before the kit's
button events, which then arrived at (521, 533) and at (1451, 1292), over the person's own windows; the
foreground went to those windows and the kit's check that the editor probe is in front failed. A series starts
right after a person hands the desk over, which is why the first run was the one to fail. The last row
reproduces it on purpose, with a probe process moving the pointer over a decoy window.

**Cause.** The kit placed the pointer and sent its click as two separate inputs, so a person's pointer move
between them sent the click to another window, and the window the test expected never came to the front.

**Fix, in the test kit (`2e778e3`).** It is in the kit, not in the launcher:

- A click or a drag's press and release is one `SendInput` call whose events carry their absolute position
  (`MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`). The system does not put other input between the events of
  one call, so the click lands on the pixel the kit chose whatever the person's pointer does.
  `the_kits_clicks_land_on_the_exact_pixel` checks it.
- Before each chord and each timed step, the kit waits until no key or button is held (1.5 s with none held, at
  most 300 s), because a person's held key joins the modifiers of the kit's hotkey chord: with a held Windows
  key, Ctrl+Alt+Shift+F9 is another chord and the launcher is rightly never summoned. That is the other way a
  person produces "summoned: not reached".
- A watch thread records the foreground changes and, through low-level hooks, which input is physical. A failure
  message then says whether a person used the keyboard or mouse during the test, with the timeline. Physical keys
  are logged without their codes and titles of other programs' windows are withheld.

**Why a user cannot hit it.** In real use the person is the only source of input: the launcher reacts to the
exact hotkey through `WM_HOTKEY`, and the pointer is where the person put it. In every traced run, each
"hotkey: received" in the launcher's log was followed by a show. Neither failure involved the launcher: in both
the launcher was never summoned, and in the reproduction the click went elsewhere before the launcher was asked
for anything.

**Proof.** The reproduction that failed 30 of 30 times with the kit of `9261192` passed 30 of 30 times with the
kit of `2e778e3`; it took three runs to fail three times. Then, after `cargo clean`, a fresh build and with
nobody using the desk, the whole suite ran 20 times in a row on `2e778e3`, each a fresh process: 20 of 20 runs
had 29 passed and 0 failed, 32 to 37 s each, no person's input recorded, no launcher or probe process left
after the series. A series while a person used the desk after the fix was not run: nobody used the desk in the
time left.

**The coordinator's failure.** Not reproduced. Its log was written before the trace, so the path cannot be read
from it. Its 10.5 s excess fits the kit's silent 5 s wait for the editor probe to come to the front followed
by the 5 s wait for the summon, the sequence a moved click produces; a held key produces the summon wait alone.
Both are closed by the fix.

**Earlier failures.** This task's first series' run 1 on `ad17a9e`, with five failures, is attributed to the
same cause from its signature: four tests stopped at "the editor probe in front", and D-06's window ended at
(371, 422) instead of (500, 423), 129 pixels off, which is what a pointer moved during the kit's drag produces.
Its log predates the input record, so that attribution is inferred, not shown. The two failures of O-05 under
processor load are the same check; with the trace, 200 runs under the same load did not fail.

## 7b. The headless indexer test's intermittent failure

**What was seen.** The lead ran `cargo +1.85.0 test --workspace` 13 times on `038c68f`: 2 runs failed, both in
`indexer_refreshes_within_the_bound_and_keeps_a_failed_source` (`crates/ft-launcher-win/tests/headless.rs`), at
about 5.2 s into that test binary, with "all sources scanned: not seen within 5s; last catalog None". The
headless binary alone passed 8 of 8.

**Cause.** The test indexes two sources, a user Start menu folder holding `Old` and a desktop folder. The indexer
scans them in parallel and publishes a catalog as each scan finishes. The test waited first for a catalog holding
`Old`, then for one with every source scanned. When the desktop scan finished first, the catalog that brought
`Old` was already the one with every source scanned and none followed it, so the second wait timed out with no
catalog at all ("last catalog None"). It is the test: the indexer published the all-scanned catalog every time.

**Shown from the indexer's messages.** A scratch test (not committed; its source and logs are kept with the run
logs) recorded every catalog the indexer sent, with each source's state:

| Condition | Trials | Desktop finished first | All-scanned catalog published | The old test's waits would fail |
| --- | --- | --- | --- | --- |
| The test's own folders | 10 | 0 | 10 | 0 |
| 200 more shortcuts in the desktop folder | 10 | 0 | 10 | 0 |
| 200 more shortcuts in the user Start menu folder | 10 | 10 | 10 | 10 |

With the test's own folders the user Start menu's catalog came 14 to 22 ms after the indexer started and the
desktop's 18 to 119 ms after, so the order is a race that the user folder usually wins; with the whole workspace running beside it, it sometimes
loses. Then the real test, with 200 more shortcuts in its user Start menu folder through a temporary switch:
5 of 5 runs failed without the fix, each with "all sources scanned: not seen within 5s; last catalog None",
the lead's message; 5 of 5 passed with it.

**Fix (`f8fafc5`).** The test waits for the all-scanned catalog only when the catalog that brought `Old` was not
already that one. Nothing in the indexer changed. U-05 still holds as before: the catalog with `Old` comes as
soon as its source is scanned, whichever source finishes first.

**After the fix.** The whole workspace suite then ran 40 times in a row on `d0d9fcb`, each a fresh `cargo +1.85.0 test --workspace` with its full log kept: 40 of 40 passed at 213 of 213. Runs 1 to about 22 ran while the lead's harness run was on the same machine.

## 8. Final run on Rust 1.85.0

Run with `rustc 1.85.0 (4d91de4e4 2025-02-17)`. Section 2 and the desktop series were measured on `2e778e3`, the
last commit that changes behaviour. The workspace tests, clippy and the gates ran on the final commit, which adds
the headless test fix (`f8fafc5`), comment changes (`d0d9fcb` and the commit that records the code owner's
confirmation, no behaviour change) and `docs/` changes.

| Check | Command | Result |
| --- | --- | --- |
| Build | `cargo +1.85.0 build --workspace --all-targets`, the same with `--all-features`, and `cargo +1.85.0 build --release --bin finaltools --target-dir target/measure` | all built |
| Workspace tests | `cargo +1.85.0 test --workspace`, 40 times in a row on `d0d9fcb`, every log kept, and once on the final commit | 41 of 41 runs: 213 passed, 0 failed, 0 ignored. Core 184: vectors 120, session rules 23, units 14, answers 6, common reading 4, forms 4, reading data 4, start rule 4, cost 2, prefixes 2, no rebuild 1. Windows crate 29: failures 18, headless 9, unit 2 |
| Desktop suite | `cargo clean`, a fresh build, then `cargo +1.85.0 test --features desktop-tests --test desktop -- --test-threads=1` 20 times in a row, each a fresh process, every run's full log kept | 20 of 20 runs: 29 passed, 0 failed, 32 to 37 s each; no person's input recorded in any test; no launcher or probe process left after the series. The failures before the fix are in section 7a |
| Clippy | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings`, the same with `--all-features`, and the measurement and desktop targets (`--release --features desktop-tests --test perf --test desktop`) | clean |
| Bounds | `cargo +1.85.0 run --release -p ft-launcher-core --example bounds`, four runs | 2,000 names of 64 letters: worst 1.31 to 1.76 ms (`a`), 0.64 to 0.92 ms (`ab`), 0.35 to 1.23 ms (`aaaab`), 2.54 to 3.26 ms (64 letters); 4,096-character name and query: worst 0.013, 0.013, 0.036 and 0.045 ms |
| Dependencies | `cargo deny --all-features check licenses sources bans` | bans ok, licenses ok, sources ok |
| Diff scan | `.github/cleanroom/diff-scan.sh <merge base> HEAD` | passed, no findings |
| Lockfile delta | `.github/cleanroom/lock-delta.sh <merge base> HEAD` | one crate added by this phase: `unicode-general-category` 1.1.0 from the registry (Apache-2.0, no dependencies of its own), for the character classes of the lead's ruling on the third review, confirmed by the code owner on 2026-12-04; the other 27 added since the merge base with main are from the first phase |
| Segment heap | the desktop test `the_launcher_asks_for_the_segment_heap` reads the manifest resource of the built executable | passed in every run above |
| Markers | `git grep -n -w -E 'GAP-[0-9]+' -- . ':(exclude)specs/'` | no match outside `specs/` |
| Open questions | `.github/cleanroom/gap-gate.sh HEAD` | at the time, failed as expected, only on the 14 entries of `specs/GAPS.md` that were `Status: open`; no marker finding. Since spec final v2 it passes (section 10) |
| Workspace | `workspace-check.sh` needs `jq`, which this machine lacks; checked by hand with `cargo metadata --no-deps --offline` | three packages, all workspace members; every tracked `Cargo.toml` is one of them; all three path dependencies carry `version = "0.0.0"` |

**The launcher's trace.** The lines added for section 7a that say when the window is shown or hidden, when the
hotkey arrives and when the window loses activation are written only in builds with the test feature; the
release build keeps only lines it writes once per launch, notice, monitor or display change, or refused
summon, none of them on a keystroke or a show. The measured release build is the one in section 2.

## 9. Not verified, and next

- **Not measured here.** PERF-04 right after a reboot; PERF-05 for a real change to the packaged apps; anything
  on more than one monitor. Steps for each are in section 5.
- **Desktop parts not run.** D-02 to D-05 and D-07 to D-11 (one monitor, or changes to the operator's
  system); the M2 part of D-06; O-02 and O-04 (they would start programs the tests could not close as their
  own); O-06 and O-07 (the system's consent prompt); U-03 (installing a package). Their core tests ran.
- **Substitutes.** S-05 clicks another application's window instead of blank desktop. S-10 checks the window
  styles that decide it, not the taskbar and Alt+Tab list themselves.
- **Failure paths not exercised.** Some failure paths cannot be triggered without a fault hook, so they are
  checked by reading the code only: the indexer's wake event failing to be created, and a failed wait on its
  handles; the pointer moving onto another monitor between the hotkey press and its handling; a window setup
  failing halfway; and the render target failing to resize. A panic is contained per job on every long-lived
  thread; only the indexer's (a catalog build that panics) has a test. The writer's, the log thread's and the
  settings watch's containment are checked by reading the code only.
- **PERF-07, what is left.** The software renderer's block of about 6.2 MB (section 2a) stays once a long
  result list has been drawn; with the segment heap the full run ends at 22.6 MB after use. For the segment heap,
  the probe's range-by-range attribution is less reliable than for the default heap (a range can be counted
  under another heap); `HeapSummary`'s committed figure per heap is the one to read. The probe exists only in
  test builds.
- **Desktop failures.** Found and fixed in the test kit (section 7a): a person's input at the same desk. After
  the fix, 20 of 20 runs passed. A series run while a person uses the desk after the fix was not run.
- **PERF-05's rise.** Not the code: the earlier commit measures the same as the current one under the same
  conditions (section 2). Why a full run's later samples are slower than a lone run's was not established.
- **Next.** Done: spec final v2 amended the spec for the fourteen answered entries, now resolved in
  `specs/GAPS.md` (section 10). Left: the questions of section 10, and review fixes as asked.

## 10. Spec final v2

**The sync.** PR #4 merged spec final v2 into `main` as `a548c3d`. `feat/01-launcher` took it as the merge
commit `c11fcc2`, with `specs/GAPS.md` taken whole from `main`; the merge changed nothing outside `specs/`, and
every existing test passed unchanged (the tests that read tables from the spec text read version 2 as they
were). On `c11fcc2` the workspace tests, clippy, `cargo deny`, the marker search and the three cleanroom
scripts passed, the gap gate with `0 open and 14 resolved entries`. PR #3 was then merged into `main` as
`1cd74b1`, after both of its checks (`cleanroom-deps`, `cleanroom-diff`) had passed on `c11fcc2`. What follows
was done on `fix/01-launcher-spec-v2` from `1cd74b1`.

**The new vectors.** Section 4a: every vector of 4.12 and 4.13 has a test named by its id, and every one passed
on the code as merged.

**The requirements read against the code.**

| Requirement | Finding |
| --- | --- |
| REQ-78 (remember-position mode before any drag) | as built: centred on the primary work area as it is at each summon, nothing written, also across a restart with the primary monitor changed (N-04) |
| REQ-79 (merged shortcuts) | as built; the comparison within one source is written in design section 2 (`PathKey`, ascending), as REQ-79 asks |
| REQ-80 (a removed user item added back) | as built, for a late failure and a late cancel as well as a late success (`late_failures_and_successes_of_a_removed_item_teach_the_item_added_back_nothing`) |
| REQ-81 (English words) | as built |
| REQ-82 (start of a match) | **differed**: a name that begins with white space had initials, readings and mixed matches (`wx` on " 微信"), and one that begins with a symbol a mixed match when the symbol was typed (`·qqyy` on ·QQ音乐). Fixed in `1e1ea28` |
| REQ-83 (what a match passes over) | the set is exactly general categories P, S and Z and White_Space (every Unicode scalar value checked). **Differed** in the mixed form, which the paragraph before the 2.5 table counts among the initials and readings forms: it did not pass over punctuation, symbols and white space between its units (`officezs` on Office·助手), and it crossed other characters typed as written (`qq½yy` on QQ½音乐, `caféyy` on Café音乐). Fixed in `1e1ea28` |
| REQ-84 (common reading) | as built; design section 3 now names the data and its version: pinyin-data 0.15.0, as the `pinyin` crate 0.11.0 ships it. X-30's premise holds: 行 is listed xíng first |
| REQ-85 (ü) | as built: `lüse` (X-03) matches, `jvjia` (X-06) does not |
| REQ-86 (exact level) | as built |
| REQ-87 (local apps off) | as built (N-01) |
| REQ-88 (executable entries) | as built; the extension is compared without case (N-03b) |
| REQ-76 (protocol entries) | as built (N-03f) |
| The sentence before the 2.5 table | the forms table of design section 3 lists every form; the two rows `1e1ea28` removed were not stated forms |

**The fix.** `1e1ea28` makes initials, readings and the mixed form start at the first displayed character or not
at all, and makes the mixed form pass over punctuation, symbols and white space between two of its units and
stop at a character of the Other class between two units. It adds no stored data and nothing per keystroke;
`tests/cost.rs` and `tests/no_rebuild.rs` pass unchanged. Its tests fail without it:
`a_name_that_starts_with_white_space_or_a_symbol_has_no_initials_or_readings_match` and
`the_mixed_form_passes_over_symbols_between_units_and_stops_at_anything_else` in `tests/answers.rs`.

**Questions the amended text leaves open.** The code keeps its earlier behaviour on each, and no vector needs
them.
1. In the mixed form (REQ-46), may a punctuation mark or symbol of N also be typed as written (`office·zs` on
   Office·助手), or is it only passed over (REQ-83)? The code accepts both.
2. In the mixed form, must characters after the last English word or Han character of N (the `!` of QQ音乐!,
   the `é` of QQ音乐é) be typed as written, or are they left out of Q? The code needs them typed as written.
3. Does REQ-41's case-insensitivity follow Unicode case folding, under which `ſ` folds to `s` and so counts as
   an English letter under REQ-81, or lower-case mapping, under which it does not? The code uses lower-case
   mapping, so `ſ` is not an English letter and the Kelvin sign `K` (lower case `k`) is.

**Windows side.** This machine's shell link object refuses to save a shortcut to any `.com` target (`E_FAIL`,
whether the file exists or not), so N-03b runs in the core and as a person's check (section 5); the headless
test checks the same rule on a real shortcut to `OLD.CMD`. N-04's desktop part needs LAYOUT-1's monitors and is
a person's check.

**Measured again.** `1e1ea28` changes the matcher, so the harness ran in full on the launcher built from the
branch head (the commits after `1e1ea28` change only tests and `docs/`), with the same declared values and
32 samples per timing (36 for PERF-02). A first attempt stopped itself before injecting anything because a
person was using the machine; the second ran with no person's input recorded.

| Budget | Spec limit | Measured: p50 / p95 / max | Result |
| --- | --- | --- | --- |
| PERF-01 | 0.1 s | in front and focused: 7.99 / 10.74 / 12.61 ms; first final frame: 36.38 / 47.03 / 48.99 ms | pass |
| PERF-02 | 0.1 s | 29.75 / 35.81 / 37.71 ms | pass |
| PERF-03 | 0.1 s | not visible: 1.23 / 2.11 / 2.24 ms; first frame without the window: 16.74 / 19.16 / 20.34 ms; opened 32 of 32 | pass |
| PERF-04 | 1 s | 59.07 / 67.18 / 102.83 ms (warm starts) | pass |
| PERF-05 | declared 10 s | watched folder alone: 878.30 / 996.53 / 1,003.19 ms; real sources: 863.07 / 993.29 / 1,011.50 ms | pass |
| PERF-06 | declared 0.1 % | 0.016 s in 600.0 s: 0.0026 % | pass |
| PERF-07 hidden | 30 MB | 13.8 MB never shown, 22.9 MB after use, 22.1 MB after the idle window | pass |
| PERF-07 shown | 80 MB | max 30.07 MB (p50 27.97) | pass |
| PERF-08 | every key, final view | 32 of 32 bursts; last character to the final view 40.09 / 57.05 / 58.05 ms | pass |

Every figure is within a few milliseconds or a few hundred kilobytes of the run on `2e778e3` (section 2).

**Final run.** On the head of `fix/01-launcher-spec-v2`, Rust 1.85.0:

| Check | Command | Result |
| --- | --- | --- |
| Workspace tests | `cargo +1.85.0 test --workspace`, three times in a row | 3 of 3 runs: 270 passed, 0 failed, 0 ignored. Core 239: vectors 171, session rules 24, units 14, answers 9, common reading 4, forms 4, reading data 4, start rule 4, cost 2, prefixes 2, no rebuild 1. Windows crate 31: failures 18, headless 11, unit 2 |
| Desktop suite | `cargo +1.85.0 test --features desktop-tests --test desktop -- --test-threads=1`, once | 32 passed, 0 failed; no person's input recorded |
| Clippy | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings`, the same with `--all-features`, and `--release --features desktop-tests --test perf --test desktop` | clean |
| Dependencies | `cargo deny --all-features check licenses sources bans` | bans ok, licenses ok, sources ok |
| Markers | `git grep -n -w -E 'GAP-[0-9]+' -- . ':(exclude)specs/'` | no match outside `specs/` |
| Open questions | `.github/cleanroom/gap-gate.sh HEAD` | passed: `specs/GAPS.md has 0 open and 14 resolved entries` |
| Diff scan | `.github/cleanroom/diff-scan.sh <merge base> HEAD` | passed, no findings |
| Lockfile delta | `.github/cleanroom/lock-delta.sh <merge base> HEAD` | no crate added, removed or changed |

This machine has no `iconv`, which the three cleanroom scripts call only as `iconv -f UTF-8 -t UTF-8` to check
that a file is UTF-8; they ran with a stand-in on the path that does exactly that check (strict UTF-8
decoding) and nothing else.

Open questions: no open GAP id. All fourteen entries of `specs/GAPS.md` are resolved on `main` by spec final v2
(REQ-73, REQ-76, REQ-78 to REQ-88; section 6), and the gap gate passes. Three questions on details the amended
text leaves open are in section 10; none needs a marker, since the code keeps its earlier behaviour there. Dependency changes: one crate added,
`unicode-general-category` 1.1.0 (Apache-2.0, from the registry, no dependencies), a dependency of
`ft-launcher-core`; it is the one change to `Cargo.lock`. The test feature `desktop-tests` of `ft-launcher-win` also turns on three features of
the `windows` crate already in the lockfile (`Win32_System_Ole`, `Win32_System_Memory`,
`Win32_System_Diagnostics_ToolHelp`) for the memory probe; the release build does not use them.

**After the review of the description.** Three commits on `fix/01-launcher-spec-v2`:

- `b836cc6` (harness only). The lead's full run on `91b80dd`, with a fresh release build, stopped in PERF-04 before
  its first sample at `tests\perf.rs:386:68` ("the launcher window"). Cause: the launcher writes
  `registered: true` when it registers its hotkey and names its window three statements later (after handing
  the indexer its first job and attaching the settings link). The harness looked for the named window once,
  right after the log line, so a slow start could fall into that gap. Reproduced with a 300 ms delay put there
  under the test feature (a local patch, not committed). The old harness stopped at the same line. The fixed
  harness passed 3 of 3, and its summon time included the delay (p50 395 ms against 63 ms without it). The
  hotkey is still pressed right after the log line; the window is now looked up inside the 5 s wait for the
  summon. So both PERF-04 timings keep the definitions of section 2. The desktop kit had no such single lookup:
  its start, the desk's editor probe and the start-order test all wait until their deadline. The launcher's
  order is unchanged: naming the window last is what makes a second start find only a launcher whose hotkey is
  registered (`the_window_is_found_only_once_its_hotkey_is_registered`).
- `bf132ec` (REQ-51). Since `1e1ea28` the mixed form passes over punctuation and symbols between two units, but
  it still marked every character of the name. It now marks every unit and only the mark runs Q typed as
  written: `officezs` on Office·助手 marks all but the dot, and `office·zs` marks all of it. Initials and
  readings already did this (H-03). The test `mixed_marks_only_what_the_query_used` in `tests/forms.rs` fails
  without the fix. Each reachable query position now carries a link to the last mark run typed on the way
  there, in a list the matcher keeps and reuses, so stored data does not grow and nothing is allocated per
  name once warm.
- `9368db6` (harness only). PERF-06 now records each second in which the hidden launcher used processor time,
  read from outside the process, with the launcher's own log lines written in the window.

**Measured again on `bf132ec`.** Two full runs on the release launcher built from `bf132ec` (`9368db6` changes
only the harness). Run 2 used the harness of `9368db6`. No person's input was recorded in either run.

| Budget | Spec limit | Run 1: p50 / p95 / max | Run 2: p50 / p95 / max | Result |
| --- | --- | --- | --- | --- |
| PERF-01 in front and focused | 0.1 s | 7.58 / 9.71 / 10.27 ms | 8.81 / 11.87 / 51.11 ms | pass |
| PERF-01 first final frame | 0.1 s | 43.57 / 45.67 / 47.47 ms | 45.92 / 53.35 / 76.57 ms | pass |
| PERF-02 | 0.1 s | 32.14 / 38.40 / 39.04 ms | 30.45 / 33.81 / 38.47 ms | pass |
| PERF-03 not visible | 0.1 s | 1.38 / 2.03 / 2.31 ms | 1.21 / 1.77 / 1.85 ms | pass |
| PERF-03 first frame without the window | 0.1 s | 19.75 / 23.59 / 28.42 ms | 15.83 / 19.19 / 21.25 ms | pass |
| PERF-04 start to summoned (warm starts) | 1 s | 61.46 / 161.98 / 224.45 ms | 64.02 / 72.85 / 76.14 ms | pass |
| PERF-05 watched folder alone | declared 10 s | 916.60 / 1,023.51 / 1,026.14 ms | 883.57 / 989.80 / 1,033.38 ms | pass |
| PERF-05 real sources | declared 10 s | 893.89 / 1,017.19 / 1,025.93 ms | 887.76 / 1,031.56 / 1,054.61 ms | pass |
| PERF-06 | declared 0.1 % | 0.156 s in 600.0 s: 0.0260 % | 0.016 s in 600.0 s: 0.0026 % | pass |
| PERF-07 hidden (never shown / after use / after idle) | 30 MB | 13.8 / 23.3 / 22.0 MB | 13.4 / 22.4 / 21.7 MB | pass |
| PERF-07 shown | 80 MB | max 29.94 MB | max 30.22 MB | pass |
| PERF-08 | every key, final view | 32 of 32; 52.53 / 67.42 / 71.78 ms | 32 of 32; 41.27 / 56.32 / 57.02 ms | pass |

PERF-04 in run 1: the p95 and maximum come from two starts (the first of the run, and the 17th) that were slow
before the log line: start to `registered: true` took 130.52 and 199.55 ms against about 35 ms for the others.
From the log line to summoned took 31.5 and 24.9 ms, as for the other starts. The time before the log line is
the launcher's own start, which these commits do not change. Run 2 had no such start (log line p95 49.85 ms).

PERF-06. The lead's run on `91b80dd` gave 0.141 s (0.0234 %) and run 1 here gave 0.156 s (0.0260 %), against
0.000 to 0.047 s before. Run 1 had only the total, so what the launcher did in that window is not known. Run 2,
on the same launcher with the per-second record, gave 0.016 s: one 15.6 ms counter step, at 102 s, and no
launcher log line in the window (no scan, display, settings or notice event). The higher figure did not come
back. It is within the declared 0.1 % either way. From now on, a run that shows it again also shows the seconds
and the log lines.

**Final run on `9368db6`.** Rust 1.85.0:

| Check | Result |
| --- | --- |
| `cargo +1.85.0 test --workspace`, three times in a row (on `bf132ec`; `9368db6` changes only the harness, which `cargo test` does not build) | 3 of 3 runs: 271 passed, 0 failed, 0 ignored (core 240, with forms 5) |
| Desktop suite, once | 32 passed, 0 failed |
| Clippy, the three variants of the table above | clean |
| `cargo deny --all-features check licenses sources bans` | bans ok, licenses ok, sources ok |
| Marker search outside `specs/` | no match |
| `.github/cleanroom/gap-gate.sh HEAD` | passed: 0 open and 14 resolved entries |
| `.github/cleanroom/diff-scan.sh 1cd74b1 HEAD` | passed, no findings |
| `.github/cleanroom/lock-delta.sh 1cd74b1 HEAD` | no crate added, removed or changed |

## 11. The fifteenth to seventeenth entries

The three questions of section 10 ("Questions the amended text leaves open") were put to the code owner, who
answered them on 2026-12-04. Spec final v3 (PR #7, merged to `main` as `db5fc45`) states the answers as REQ-89,
REQ-90 and REQ-91. It amends REQ-46, REQ-81, REQ-86 and the paragraph before the 2.5 table, adds the vectors of
section 4.14 (section 4b), and marks entries 15 to 17 of `specs/GAPS.md` resolved. All seventeen entries are
resolved and the gap gate passes. The two details first built as the lead's rulings are now the spec's: a run
between two units is typed whole or left out whole (REQ-89), and so is the run after the last unit (REQ-90).
The code owner accepted both on 2026-12-04. Design section 3 has the forms table and the character classes.

| Entry | Answer | As built | Tests |
| --- | --- | --- | --- |
| 15th (REQ-89) | A mark of N in the mixed form may be typed as written or left out: the present behaviour stays | No behaviour change. A run of punctuation and symbols between two units is passed over or typed whole as written; separate runs each on their own; a part of one run is neither (`office·zs` does not find Office··助手), as REQ-89 states | `gap_15_a_run_of_marks_between_units_is_passed_over_or_typed_whole` (passes before and after: it pins), rows in `tests/forms.rs` |
| 16th (REQ-90) | The characters after the last English word or Han character may always be left out | They may be left out whatever their class, or typed as written as before; they are one run, left out or typed whole, as REQ-90 states. `qqyy` finds QQ音乐!, QQ音乐é and QQ音乐 ②; `qqyy!` and `qqyy?` do not find QQ音乐!?. At the prefix level, never exact (REQ-86); marks only what Q used (REQ-51). A prefix of the mixed form is still not a match (`qqy` on QQ音乐!) | `gap_16_the_characters_after_the_last_unit_may_be_left_out_whole` (fails without the change), rows in `tests/forms.rs` |
| 17th (REQ-91) | Neither the Kelvin sign nor the long s is an English letter; only A to Z, a to z and their full-width forms | Judged on the character as written in N. The Kelvin sign and the long s are Other characters: they start no word and stop a match (`kt` on "Kelvin Tools" and `kyy` on K音乐, each written with the Kelvin sign, no longer match). Literal matching and the query's folding are unchanged: the Kelvin sign folds to `k` on both sides, the long s stays `ſ` | `gap_17_english_letters_are_a_to_z_and_their_full_width_forms_as_written` (fails without the change), rows in `tests/forms.rs`; the code point sweep `exactly_punctuation_symbols_separators_and_white_space_are_passed_over` now covers the Kelvin sign too |

`tests/prefixes.rs` lists exactly the same holes as before. The mixed form's missing prefixes stay missing: no
vector name has characters after its last unit, and `qqy` on QQ音乐! is pinned in `tests/forms.rs`.

**Read against spec final v3.** After the merge of `main` (`a40c9dd`), every vector of 4.14 passed on the code
as it stood (section 4b). REQ-89 to REQ-91 and the amended REQ-46, REQ-81 and REQ-86 were then read against the
code, not only against their vectors. No difference was found, so the code is unchanged; comments now cite the
requirements.
- REQ-89: a run between two units is left out or typed whole; separate runs are each decided on their own;
  any other character between two units stops the match, typed or not.
- REQ-90: the trailing run is left out or typed whole, whatever its class. A mixed match is always at the
  prefix level: Q holds readings where N has Han characters, so it can never equal N, and only a literal match
  can be exact (REQ-86). The last unit must be reached in full: a Han character's full reading is never cut,
  and every English character is consumed in order.
- REQ-81: digits are 0 to 9 and their full-width forms. The code classes a character as a digit when it maps
  to 0 to 9 after full-width mapping and lower case, which is exactly those twenty characters.
- REQ-91 does not change REQ-41 and REQ-42; the literal match is unchanged.

Two behaviours spec final v3 does not determine keep the code's present behaviour and are put to the code
owner as questions:
1. Under REQ-89, when white space stands inside a run of punctuation or symbols between two units (Office · -
   助手), is that one run (typed or left out whole) or two runs, each decided on its own? The code treats it as
   one run: white space is not a character of the name (REQ-48), so `office·zs` does not find that name.
2. Under REQ-41 and REQ-42, does a literal `s` find the long s, as it does under Unicode case folding? The code
   uses lower-case mapping: `k` finds the Kelvin sign literally, `s` does not find the long s.

**Measured again.** The last full harness run was on the launcher built from `e290174`, with no person's input
recorded. By the code owner's decision of 2026-12-04, the final head of this pull request has no full harness
run and no independent review; the commits after `e290174` change no code that runs (the merge of `main` adds
only `specs/`, and `a40c9dd` onwards adds tests, comments and docs). Every budget passes:

| Budget | Spec limit | Measured: p50 / p95 / max | Result |
| --- | --- | --- | --- |
| PERF-01 | 0.1 s | in front and focused: 9.19 / 12.24 / 13.28 ms; first final frame: 37.18 / 45.64 / 50.30 ms | pass |
| PERF-02 | 0.1 s | 30.95 / 39.88 / 40.62 ms | pass |
| PERF-03 | 0.1 s | not visible: 1.29 / 1.77 / 1.98 ms; first frame without the window: 16.50 / 17.60 / 18.81 ms; opened 32 of 32 | pass |
| PERF-04 | 1 s | 62.62 / 74.74 / 143.58 ms (warm starts) | pass |
| PERF-05 | declared 10 s | watched folder alone: 873.29 / 1,007.74 / 1,044.16 ms; real sources: 872.71 / 998.03 / 1,003.38 ms | pass |
| PERF-06 | declared 0.1 % | 0.016 s in 600.0 s: 0.0026 %; one 15.6 ms step, at 187 s; no launcher log line in the window | pass |
| PERF-07 hidden | 30 MB | 13.3 MB never shown, 23.3 MB after use, 22.1 MB after the idle window | pass |
| PERF-07 shown | 80 MB | max 29.85 MB (p50 27.53) | pass |
| PERF-08 | every key, final view | 32 of 32 bursts; 41.15 / 56.36 / 57.51 ms | pass |

**Final run.** On the head after the merge of `main`, Rust 1.85.0:
- Workspace tests, three runs in a row: 3 of 3, 296 passed, 0 failed, 0 ignored. Core 265: vectors 193, session
  rules 24, units 14, answers 12, forms 5, common reading 4, reading data 4, start rule 4, cost 2, prefixes 2,
  no rebuild 1. Windows crate 31.
- Desktop suite, once: 32 of 32.
- Clippy, the three variants: clean. `cargo deny --all-features check licenses sources bans`: ok.
- No marker outside `specs/`. Gap gate passes with all seventeen entries resolved. Diff scan: no findings.
  Lockfile: no change.
