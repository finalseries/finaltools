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
| Code measured | the launcher and the harness at commit `ad17a9e`, the last commit that changes code: every answer of `specs/GAPS.md` is in it and no stop is left (section 6). The commits after it change only `docs/` and the forms table test |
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

Each timing was taken 32 times (36 for PERF-02) in one full run on commit `ad17a9e`, with the declared values
unchanged: 32 samples per timing and a 600-second idle window. p95 is the nearest-rank 95th percentile, as the
spec measures. All raw values are listed under the table.

| Budget | Spec limit | Measured: p50 / p95 / max | Result |
| --- | --- | --- | --- |
| PERF-01 hotkey to visible and ready for input | 0.1 s | in front with the input focused: 7.73 / 11.50 / 11.50 ms; first screen frame equal to the final one: 37.22 / 45.01 / 45.14 ms | pass |
| PERF-02 one character to its results | 0.1 s | first screen frame equal to the final one: 30.60 / 36.32 / 38.96 ms | pass |
| PERF-03 Enter to the window gone | 0.1 s | not visible: 1.08 / 1.73 / 5.61 ms; first screen frame without the window: 17.28 / 19.01 / 21.99 ms; the item opened 32 of 32 times | pass |
| PERF-04 start to summon and type | 1 s | 59.97 / 76.60 / 135.25 ms (warm starts) | pass for warm starts; a start right after boot is in section 5 |
| PERF-05 source change to the catalog | declared 10 s | a watched folder alone: 881.35 / 1,065.56 / 1,125.26 ms; this machine's real sources with a watched folder in the user desktop's place: 865.66 / 1,044.05 / 1,086.76 ms (release indexer) | pass, on this machine's own sources too |
| PERF-06 idle processor use, hidden | declared at most 0.1 % of one logical processor over 600 s, from 60 s after the last hide | 0.016 s of processor time in 600.0 s: 0.0026 % (one step of the 15.6 ms counter) | pass |
| PERF-07 memory, hidden | 30 MB | private bytes: 12.6 MB before the first summon, 22.8 MB after use, 22.1 MB after the idle window (working set 36.1, 67.7, 67.6 MB) | pass; section 2a |
| PERF-07 memory, shown | 80 MB | private bytes, sampled after each PERF-01 and PERF-02 sample: max 29.99 MB (p50 28.00) | pass |
| PERF-08 20 characters in one burst | every key taken, final result for the whole input | 32 of 32 bursts with all 20 characters in the input box and the final view equal to that of the whole input; last character to that view: 58.03 / 82.75 / 89.36 ms, inside the PERF-02 limit | pass |

Every budget passes. Against the run on `63e6543`, the earlier measured code: PERF-05's p95 rose from about
0.87 s to about 1.05 to 1.07 s on both paths, still about a tenth of the declared 10 s. Its samples grow over the
run (from about 0.78 s to about 1.1 s), as they did in that run (0.78 to 0.87 s), more steeply this time. The
answers of 2026-12-04 do not change the indexer or the scanner; the cause of the steeper rise was not
investigated. PERF-04's maximum, 135.25 ms, is
the first start of the run (process start to the log line 109.61 ms, against about 35 ms for the others).
PERF-06 is one tick of the processor-time counter in 600 s, where the run on `63e6543` showed none. The other
figures are within a few milliseconds or a few hundred kilobytes of that run.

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
  line: 35.32 / 47.95 / 109.61 ms. These are warm starts: the files are in the system's cache, which a start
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
- **Screen captures.** One capture of the window takes 10.20 ms on this machine. Frame times therefore carry
  up to about 10 ms of sampling step, plus the compositor's frame delay, and are upper bounds of when the
  pixels were on screen.

**Raw values (ms unless stated), commit `ad17a9e`.**

```text
launcher: target/measure/release/finaltools.exe
catalog: 2000 benchmark user items, 2 test user items, plus what this machine's own sources publish
real source StartMenuUser: ok, 56 items (771.3 ms)
real source StartMenuCommon: ok, 80 items (927.0 ms)
real source DesktopUser: ok, 29 items (389.0 ms)
real source DesktopCommon: ok, 14 items (188.3 ms)
real source PackagedApps: ok, 48 items (486.9 ms)
real sources, scanned once: 8 names with one target whose shortcuts disagree on arguments or start directory; 7 decided by the source order, 1 by the shortcut file path within one source
real sources: every source scanned and the catalog published after 629.6 ms; 160 entries
  catalog entries from StartMenuUser: 48 (Fresh)
  catalog entries from StartMenuCommon: 58 (Fresh)
  catalog entries from DesktopUser: 4 (Fresh)
  catalog entries from DesktopCommon: 2 (Fresh)
  catalog entries from PackagedApps: 48 (Fresh)
PERF-04 process start to the hotkey registered, as the log shows it: n=32 p50=35.32ms p95=47.95ms max=109.61ms
  raw (ms): 109.61 36.15 47.95 35.33 33.71 33.76 35.32 37.46 32.86 38.31 34.33 32.76 42.19 33.93 33.83 33.79 35.68 33.28 35.79 33.15 39.06 39.10 32.07 40.56 33.34 40.50 31.02 35.12 34.41 36.16 37.02 35.90
PERF-04 process start to summoned, in front and focused (the hotkey pressed once, right after the log line): n=32 p50=59.97ms p95=76.60ms max=135.25ms
  raw (ms): 135.25 63.10 76.60 61.52 61.84 64.05 62.61 61.45 58.46 71.47 60.57 56.50 64.90 57.72 56.82 58.12 59.11 55.74 59.97 57.64 71.33 62.29 55.29 66.60 58.57 64.14 59.69 57.86 59.57 59.09 60.77 59.93
launcher log after 6.9 s: 0 scan problem or panic lines
PERF-07 hidden, never shown: private 12.6 MB, working set 36.1 MB
window: RECT { left: 800, top: 273, right: 1760, bottom: 423 }
one screen capture of the window: 10.20 ms
PERF-01 key-down to shown, in front, input focused: n=32 p50=7.73ms p95=11.50ms max=11.50ms
  raw (ms): 8.08 8.16 7.59 8.99 11.50 6.67 7.67 7.89 9.09 6.97 7.73 7.51 7.54 8.13 6.46 6.91 7.61 6.14 8.75 6.74 7.49 8.36 6.06 9.52 8.48 7.97 10.20 11.50 6.71 6.39 11.23 7.91
PERF-01 key-down to the first screen frame equal to the final one (input box masked): n=32 p50=37.22ms p95=45.01ms max=45.14ms
  raw (ms): 36.54 34.42 37.66 37.23 43.71 40.09 39.09 35.74 35.03 38.53 37.18 36.69 45.01 42.70 38.19 43.25 41.56 38.71 45.14 34.65 35.02 34.72 42.64 35.40 39.37 39.29 36.29 35.91 35.86 37.22 36.35 36.05
PERF-02 character injected to the first frame equal to the final one: n=36 p50=30.60ms p95=36.32ms max=38.96ms
  raw (ms): 34.18 31.02 27.57 31.49 29.43 30.83 36.32 33.03 32.53 24.87 30.47 30.33 38.96 33.18 32.27 34.94 29.73 25.58 33.03 29.75 32.89 27.60 29.81 30.60 29.58 32.32 26.61 29.28 28.02 27.83 31.95 30.42 34.01 30.47 30.69 32.46
PERF-08 query: "微信网易云音乐记事本计算器腾讯会议银行客"
PERF-08 bursts with a character missing or a final view not that of the whole input: 0 of 32
PERF-08 last character injected to the first frame equal to the whole input's view: n=32 p50=58.03ms p95=82.75ms max=89.36ms
  raw (ms): 46.92 82.75 65.34 48.67 39.16 49.40 43.37 59.03 65.10 58.03 65.16 60.89 49.97 58.92 61.35 62.21 66.31 59.24 73.99 57.31 50.88 49.70 50.49 49.72 64.17 57.42 57.46 47.84 61.70 45.61 74.46 89.36
PERF-03 probe opened: 32 of 32
PERF-03 Enter key-down to the window not visible: n=32 p50=1.08ms p95=1.73ms max=5.61ms
  raw (ms): 1.45 1.04 5.61 1.03 1.05 1.22 1.73 1.10 1.03 1.21 1.25 1.00 1.28 1.18 0.82 1.07 0.78 0.93 0.84 1.46 1.02 1.01 1.02 1.08 1.19 1.19 0.94 1.63 1.18 1.03 1.09 1.48
PERF-03 Enter key-down to the first frame that differs from the shown window: n=32 p50=17.28ms p95=19.01ms max=21.99ms
  raw (ms): 18.45 18.23 21.99 14.39 15.74 18.21 18.13 15.62 16.84 17.95 17.07 18.60 17.28 15.33 14.56 18.67 17.29 15.45 16.48 18.03 17.52 16.23 17.02 17.01 18.28 19.01 17.33 17.88 13.83 15.87 15.78 17.44
PERF-07 hidden after use: private 22.8 MB, working set 67.7 MB
PERF-07 shown, private MB, sampled after each PERF-01 and PERF-02 sample: n=68 p50=28.00MB p95=29.69MB max=29.99MB
  raw (MB): 17.68 17.21 18.59 18.50 17.19 17.59 18.63 18.72 17.32 16.88 18.67 18.96 17.20 16.91 18.28 18.27 17.61 17.25 19.74 18.55 17.18 17.29 18.64 18.51 18.34 17.16 18.37 18.27 17.20 18.28 18.75 18.72 29.69 29.87 29.62 29.47 28.03 28.12 28.21 28.60 28.34 28.23 29.38 28.55 29.55 29.60 28.00 28.19 28.66 28.31 28.47 28.46 29.26 28.46 29.58 29.52 27.82 28.28 28.26 28.50 28.64 28.27 29.46 28.93 29.99 29.72 28.09 28.19
PERF-06 window started
PERF-06: 0.016 s of processor time in 600.0 s = 0.0026 % of one logical processor
PERF-07 hidden after the idle window: private 22.1 MB, working set 67.6 MB
PERF-07 hidden samples (private MB): 12.6 22.8 22.1 
PERF-05 shortcut created in a watched folder to a published catalog holding it (release indexer): n=32 p50=881.35ms p95=1065.56ms max=1125.26ms
  raw (ms): 794.35 790.32 781.97 798.01 815.19 813.88 824.59 791.18 817.62 827.88 862.50 855.02 818.94 864.45 881.35 917.24 920.44 913.92 864.50 948.74 912.08 903.91 905.32 951.42 978.01 995.87 1020.87 1065.56 1037.22 1003.12 1013.26 1125.26
PERF-05 on the real sources: 156 entries at the start
PERF-05 on this machine's real sources (read only) plus a watched temporary folder in the user desktop's place: shortcut created to a published catalog holding it (release indexer): n=32 p50=865.66ms p95=1044.05ms max=1086.76ms
  raw (ms): 782.01 784.49 776.09 820.65 806.41 826.11 796.27 857.97 836.42 818.29 872.62 865.92 863.80 873.36 908.37 902.35 908.26 941.95 939.57 934.54 830.63 865.66 841.22 853.01 846.19 999.23 1044.05 1020.70 1027.92 1019.75 980.22 1086.76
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

Every source scanned without an error. In the full run on `ad17a9e`, the indexer had scanned all five and
published the catalog 629.6 ms after it started (238.4 ms in the run on `63e6543`; the first scans of this run
took longer, see the raw values).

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
use it. On this machine, the full run on `ad17a9e` counted the 8 names again: the source order decides 7 of them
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

## 6. Open questions in `specs/GAPS.md`

The code owner answered every entry. The code follows every answer and has no stop left: no marker is left
outside `specs/`, and the local gap gate fails only on the fourteen entries that are still `Status: open` in
the file, which changes only with the spec. Each answer was implemented in its own commit, which removed the
stop, its marker and its marker test, made the answer the rule and added tests that pin it.

| Entry | Subject | Answer, as built | Answered | Commit |
| --- | --- | --- | --- | --- |
| 1st | Common reading of a multi-reading character inside a word | The first listed reading, except in the word table | 2026-12-03 | `9eb65be` |
| 2nd | ASCII spelling of ü in a reading | `v` or `u`, and `ü` itself; readings written with `u` unchanged | 2026-12-04 | `b80b571` |
| 3rd | Whether a case or letter-digit change starts an English word | Lower to upper, and letter to digit either way, start a word; upper to upper does not | 2026-12-04 | `ee4ae38` |
| 4th | Whether initials or readings may start after the beginning of the name | From the start only | 2026-12-03 | `fddfac0` |
| 5th | Pinned and recent system entries while "search local apps" is off | Hidden, records kept, shown again in the same order when turned on | 2026-12-04 | `e089016` |
| 6th | Level of a whole-name match through removed spaces or readings | The prefix level | 2026-12-04 | `ddf529f` |
| 7th | Launch of one entry whose shortcuts (same name and target) disagree on arguments or start directory | The first source's shortcut (user Start menu, common Start menu, user desktop, public desktop); within one source, the one whose shortcut path sorts first | 2026-12-04 | `a23e829`, `d3df718` |
| 8th | `.com`, `.bat` and `.cmd` targets and "run as administrator" | They count | 2026-12-03 | `e23c5b7` |
| 9th | Remember-position mode before any drag | The WIN-07 fallback | 2026-12-03 | `c9e6045` |
| 10th | "Open location" for a protocol entry | Not offered; the rest of the menu works | 2026-12-04 | `883f82a` |
| 11th | Aliases and history of a removed user item that is added back | Removal deletes them; adding back is a new entry | 2026-12-04 | `f7cc145` |
| 12th | Start directory of a `.com`, `.bat` or `.cmd` user item | Its own folder | 2026-12-03 | `e23c5b7` |
| 13th | Whether a digit run in a name is English text | It is a word: first digit as initial (REQ-43), as written in a mixed form (REQ-46) | 2026-12-04 | `55e3223` |
| 14th | Whether initials or readings may pass over other text | Over punctuation, white space and symbols between the units used, never over a letter, a digit or a Han character | 2026-12-04 | `904bf8e` |

`ad17a9e` removed what only the stops needed: the unresolved view and the unresolved launch notice with their
texts, the session's containment of markers, and the example that measured unresolved shares. The per-job
panic containment of the Windows side stays (design section 5).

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
| The three forms above passing over symbols and white space that stand between the words or Han characters they use | `wxw` on 微信·网页版, `weixinwang` on 微信·网页版 | REQ-43 to REQ-45 (fourteenth entry) | kept |
| Q is the whole of a name with Han and English text: each Han run as its full readings or as its reading initials, the other text (letters and digits) as written, in N's order | `qqyy`, `qqyinyue` on QQ音乐; `wx2`, `weixin2` on 微信2 | REQ-46 (thirteenth entry for digits) | kept |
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

## 8. Final run on Rust 1.85.0

Run on commit `ad17a9e`, the last commit that changes code, with `rustc 1.85.0 (4d91de4e4 2025-02-17)`. Section 2
was measured on it too. The two commits after it add rows to the forms table test (`e99b843`) and change only
`docs/`; the workspace tests and clippy ran with those rows in place.

| Check | Command | Result |
| --- | --- | --- |
| Build | `cargo +1.85.0 build --workspace --all-targets`, the same with `--all-features`, and `cargo +1.85.0 build --release --bin finaltools --target-dir target/measure` | all built |
| Workspace tests | `cargo +1.85.0 test --workspace` | 207 passed, 0 failed, 0 ignored. Core 178: vectors 120, session rules 22, units 14, answers 6, reading data 4, start rule 4, common reading 3, forms 3, prefixes 2. Windows crate 29: failures 18, headless 9, unit 2 |
| Desktop suite | `cargo +1.85.0 test --features desktop-tests --test desktop -- --test-threads=1`, every run's full log kept | two series of ten. First series: runs 2 to 10 had 28 passed, 0 failed; run 1 had 23 passed and 5 failed: `a_click_on_a_row_opens_it`, `o09_packaged_app_menu_has_no_open_location`, `perf08_twenty_fast_characters` and `s06_s07_input_retention_never_and_immediately` on the kit's check "the editor probe in front", and `d06_remembered_position_after_a_drag` with the window at (371, 422) instead of (500, 423). That run overlapped `cargo deny`, the lockfile delta script and `cargo metadata`, started from this session in the same minute; no other run did, so the likely cause is another process taking the foreground, but that was not proven. Second series, with nothing else running: 10 of 10 runs had 28 passed, 0 failed, 33 to 36 s each. So 1 of 20 runs failed, 0 of the 10 with nothing running beside them. No launcher or probe process was left after either series |
| Clippy | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings`, the same with `--all-features`, and the measurement target (`--features desktop-tests --test perf`, which `--all-targets` leaves out because it is not a test that `cargo test` runs) | clean |
| Bounds | `cargo +1.85.0 run --release -p ft-launcher-core --example bounds` | 2,000 names of 64 letters: worst 2.15 ms (`a`), 0.78 ms (`ab`), 0.63 ms (`aaaab`), 2.44 ms (64 letters); 4,096-character name and query: worst 0.017, 0.012, 0.054 and 0.043 ms |
| Dependencies | `cargo deny --all-features check licenses sources bans` | bans ok, licenses ok, sources ok |
| Diff scan | `.github/cleanroom/diff-scan.sh <merge base> HEAD` | passed, no findings |
| Lockfile delta | `.github/cleanroom/lock-delta.sh <merge base> HEAD` | 27 crates added since the merge base with main, all from the first phase (the `windows`, `pinyin` and `serde_json` trees); `Cargo.lock` is unchanged by this phase |
| Segment heap | the desktop test `the_launcher_asks_for_the_segment_heap` reads the manifest resource of the built executable | passed in every run above |
| Markers | `git grep -n -w -E 'GAP-[0-9]+' -- . ':(exclude)specs/'` | no match outside `specs/` |
| Open questions | `.github/cleanroom/gap-gate.sh HEAD` | fails as expected, only on the 14 entries of `specs/GAPS.md` that are `Status: open`; no marker finding |
| Workspace | `workspace-check.sh` needs `jq`, which this machine lacks; checked by hand with `cargo metadata --no-deps --offline` | three packages, all workspace members; every tracked `Cargo.toml` is one of them; all three path dependencies carry `version = "0.0.0"` |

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
  result list has been drawn; with the segment heap the full run ends at 22.8 MB after use. For the segment heap,
  the probe's range-by-range attribution is less reliable than for the default heap (a range can be counted
  under another heap); `HeapSummary`'s committed figure per heap is the one to read. The probe exists only in
  test builds.
- **Desktop failures.** In this task, 1 of 20 desktop runs failed, the one that ran beside other commands
  (section 8); its log is kept in full. In the earlier task, on `a23e829`, 1 of 8 runs had one failing test
  whose name was not kept; on `63e6543`, 0 of 10.
- **PERF-05's rise.** Its p95 went from about 0.87 s to about 1.05 s between `63e6543` and `ad17a9e`, with
  no change to the indexer or the scanner; still about a tenth of the declared bound. Not investigated.
- **Next.** The spec amendment for the fourteen answered entries, which then become resolved in
  `specs/GAPS.md`; review fixes as asked.

Open questions: none open in the code. All fourteen entries of `specs/GAPS.md` are answered by the code owner
(the first, fourth, eighth, ninth and twelfth on 2026-12-03, the others on 2026-12-04, with the commits in
section 6) and stay `Status: open` in the file until the spec is amended. Dependency changes: none;
`Cargo.lock` is unchanged. The test feature `desktop-tests` of `ft-launcher-win` also turns on three features of
the `windows` crate already in the lockfile (`Win32_System_Ole`, `Win32_System_Memory`,
`Win32_System_Diagnostics_ToolHelp`) for the memory probe; the release build does not use them.
