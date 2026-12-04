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
| Code measured | the launcher and the harness at commit `63e6543`. After it, `a23e829` changes which shortcut the seventh open question's entries launch (section 3) and was verified in section 8, but the budgets were not measured again on it; every other later commit changes only `docs/` |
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

Each timing was taken 32 times (36 for PERF-02) in one run on the final code, with the declared values
unchanged. p95 is the nearest-rank 95th percentile, as the spec measures. All raw values are listed under the
table.

| Budget | Spec limit | Measured: p50 / p95 / max | Result |
| --- | --- | --- | --- |
| PERF-01 hotkey to visible and ready for input | 0.1 s | in front with the input focused: 8.65 / 12.69 / 16.01 ms; first screen frame equal to the final one: 36.50 / 43.67 / 51.93 ms | pass |
| PERF-02 one character to its results | 0.1 s | first screen frame equal to the final one: 29.98 / 34.67 / 37.82 ms | pass |
| PERF-03 Enter to the window gone | 0.1 s | not visible: 1.11 / 1.42 / 2.37 ms; first screen frame without the window: 17.01 / 19.04 / 19.11 ms; the item opened 32 of 32 times | pass |
| PERF-04 start to summon and type | 1 s | 59.38 / 67.07 / 74.77 ms (warm starts) | pass for warm starts; a start right after boot is in section 5 |
| PERF-05 source change to the catalog | declared 10 s | a watched folder alone: 817.69 / 869.66 / 870.71 ms; this machine's real sources with a watched folder in the user desktop's place: 820.41 / 868.17 / 871.04 ms (release indexer) | pass, on this machine's own sources too |
| PERF-06 idle processor use, hidden | declared at most 0.1 % of one logical processor over 600 s, from 60 s after the last hide | 0.000 s of processor time in 600.0 s: 0.0000 % (the counter's step is 15.6 ms, so below 0.003 %) | pass |
| PERF-07 memory, hidden | 30 MB | private bytes: 13.5 MB before the first summon, 23.1 MB after use, 22.4 MB after the idle window (working set 37.0, 67.7, 67.6 MB) | pass, and inside the lead's target for this fix (at most 27 MB after use); section 2a |
| PERF-07 memory, shown | 80 MB | private bytes, sampled after each PERF-01 and PERF-02 sample: max 30.33 MB (p50 28.29) | pass |
| PERF-08 20 characters in one burst | every key taken, final result for the whole input | 32 of 32 bursts with all 20 characters in the input box and the final view equal to that of the whole input; last character to that view: 58.11 / 74.28 / 74.83 ms, inside the PERF-02 limit | pass |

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
  line: 33.79 / 39.37 / 48.89 ms. These are warm starts: the files are in the system's cache, which a start
  right after boot is not.
  An earlier attempt, pressing the hotkey every 15 ms until the window showed, kept only the starts whose
  first show took under 15 ms. Its numbers are not used.
- **PERF-05.** The release-built indexer (`ft_launcher_win::indexer`) runs twice: on a temporary Start menu
  folder alone, and on this machine's real sources (read only) with a temporary folder in the user desktop's
  place, so the catalog holds the real entries, including those whose shortcuts disagree (4 with the user
  desktop replaced). The time runs from just before a shortcut file is created to the first published catalog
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
- **Screen captures.** One capture of the window takes 10.13 ms on this machine. Frame times therefore carry
  up to about 10 ms of sampling step, plus the compositor's frame delay, and are upper bounds of when the
  pixels were on screen.

**Raw values (ms unless stated).**

```text
launcher: target/measure/release/finaltools.exe
catalog: 2000 benchmark user items, 2 test user items, plus what this machine's own sources publish
real source StartMenuUser: ok, 56 items (236.6 ms)
real source StartMenuCommon: ok, 80 items (136.1 ms)
real source DesktopUser: ok, 29 items (56.0 ms)
real source DesktopCommon: ok, 14 items (20.1 ms)
real source PackagedApps: ok, 48 items (223.1 ms)
real sources: every source scanned and the catalog published after 234.0 ms; 160 entries
  catalog entries from StartMenuUser: 48 (Fresh)
  catalog entries from StartMenuCommon: 58 (Fresh)
  catalog entries from DesktopUser: 4 (Fresh)
  catalog entries from DesktopCommon: 2 (Fresh)
  catalog entries from PackagedApps: 48 (Fresh)
  entries whose shortcuts disagree on arguments or start directory: 8 (built, shown and searchable; only their launch stops)
PERF-04 process start to the hotkey registered, as the log shows it: n=32 p50=33.79ms p95=39.37ms max=48.89ms
  raw (ms): 38.42 35.84 32.82 31.88 38.14 39.37 39.28 35.75 35.31 30.85 36.86 35.13 48.89 32.55 35.02 32.05 33.34 34.08 32.41 32.01 32.12 39.19 34.53 32.92 31.91 34.36 32.94 33.68 32.69 33.79 30.87 34.48
PERF-04 process start to summoned, in front and focused (the hotkey pressed once, right after the log line): n=32 p50=59.38ms p95=67.07ms max=74.77ms
  raw (ms): 66.49 61.97 57.11 58.79 62.64 67.07 64.71 64.60 59.38 61.44 64.78 62.87 74.77 58.28 60.77 56.98 58.92 60.61 58.96 57.73 57.40 66.29 61.07 57.09 59.62 58.38 58.30 59.16 56.65 62.61 57.03 52.38
launcher log after 5.7 s: 0 scan problem or panic lines
PERF-07 hidden, never shown: private 13.5 MB, working set 37.0 MB
window: RECT { left: 800, top: 273, right: 1760, bottom: 423 }
one screen capture of the window: 10.13 ms
PERF-01 key-down to shown, in front, input focused: n=32 p50=8.65ms p95=12.69ms max=16.01ms
  raw (ms): 10.59 10.57 10.28 11.56 16.01 12.39 9.04 9.24 11.12 7.92 11.89 7.21 8.98 9.65 9.84 8.19 7.71 7.43 8.26 8.65 10.46 8.10 8.05 7.94 8.18 7.44 8.02 8.65 8.36 6.71 10.60 12.69
PERF-01 key-down to the first screen frame equal to the final one (input box masked): n=32 p50=36.50ms p95=43.67ms max=51.93ms
  raw (ms): 32.97 32.82 35.36 34.69 43.67 37.43 33.10 35.19 34.94 35.05 36.05 35.76 37.97 36.78 51.93 37.10 36.57 37.81 36.11 36.37 36.86 36.50 36.22 36.66 38.43 36.81 36.95 38.35 36.85 35.38 33.10 41.18
PERF-02 character injected to the first frame equal to the final one: n=36 p50=29.98ms p95=34.67ms max=37.82ms
  raw (ms): 27.84 33.71 28.53 27.08 26.69 27.47 31.34 29.82 32.10 28.07 32.16 27.76 32.78 27.78 27.59 31.24 34.67 31.06 29.98 31.05 27.93 28.33 26.91 30.39 29.41 27.86 31.83 32.37 37.82 31.23 31.49 27.25 29.59 31.16 30.68 31.64
PERF-08 query: "微信网易云音乐记事本计算器腾讯会议银行客"
PERF-08 bursts with a character missing or a final view not that of the whole input: 0 of 32
PERF-08 last character injected to the first frame equal to the whole input's view: n=32 p50=58.11ms p95=74.28ms max=74.83ms
  raw (ms): 65.75 74.83 57.59 65.32 56.92 57.82 56.82 58.48 55.58 51.10 56.58 71.16 58.41 56.50 71.00 65.13 69.19 58.11 58.48 65.07 64.93 68.89 56.15 52.98 54.87 50.40 57.21 50.87 74.28 52.92 59.08 63.42
PERF-03 probe opened: 32 of 32
PERF-03 Enter key-down to the window not visible: n=32 p50=1.11ms p95=1.42ms max=2.37ms
  raw (ms): 1.21 1.14 0.94 1.25 1.19 1.40 0.95 1.42 1.07 1.00 1.11 0.94 1.00 1.15 0.94 0.84 2.37 1.37 0.89 1.15 1.01 1.12 1.02 0.99 1.16 1.28 0.96 1.05 1.06 1.26 1.21 1.35
PERF-03 Enter key-down to the first frame that differs from the shown window: n=32 p50=17.01ms p95=19.04ms max=19.11ms
  raw (ms): 18.15 17.42 18.02 18.48 17.40 16.31 14.47 15.27 13.63 12.83 18.12 19.04 17.87 16.18 11.81 12.67 12.62 13.17 12.47 17.40 14.71 18.27 17.52 15.45 14.75 17.34 16.13 17.06 18.52 17.94 19.11 17.01
PERF-07 hidden after use: private 23.1 MB, working set 67.7 MB
PERF-07 shown, private MB, sampled after each PERF-01 and PERF-02 sample: n=68 p50=28.29MB p95=29.88MB max=30.33MB
  raw (MB): 17.77 16.97 18.71 18.50 16.97 18.73 19.60 18.39 17.16 18.45 18.34 18.38 18.51 16.84 18.30 18.68 17.14 17.02 19.67 18.73 17.56 16.77 18.40 18.33 18.31 17.20 18.70 18.58 17.06 16.84 18.49 19.52 30.33 28.39 28.39 28.53 29.12 28.46 28.65 29.75 28.83 29.80 29.94 28.29 28.16 28.50 28.95 28.43 28.56 29.78 28.75 29.70 29.75 28.42 28.39 28.64 29.00 28.56 28.55 29.68 29.00 29.88 30.11 28.72 28.64 28.96 29.15 28.88
PERF-06 window started
PERF-06: 0.000 s of processor time in 600.0 s = 0.0000 % of one logical processor
PERF-07 hidden after the idle window: private 22.4 MB, working set 67.6 MB
PERF-07 hidden samples (private MB): 13.5 23.1 22.4
PERF-05 shortcut created in a watched folder to a published catalog holding it (release indexer): n=32 p50=817.69ms p95=869.66ms max=870.71ms
  raw (ms): 779.21 780.13 783.57 782.47 776.43 779.36 783.33 795.27 809.34 795.75 802.16 803.49 814.18 807.30 806.29 817.69 826.54 842.16 827.20 826.97 827.96 835.51 848.88 846.11 850.65 848.73 856.37 857.16 868.86 863.79 869.66 870.71
PERF-05 on the real sources: 156 entries at the start, 4 of them with disagreeing shortcuts
PERF-05 on this machine's real sources (read only) plus a watched temporary folder in the user desktop's place: shortcut created to a published catalog holding it (release indexer): n=32 p50=820.41ms p95=868.17ms max=871.04ms
  raw (ms): 772.54 785.88 776.77 782.41 785.55 789.08 784.04 792.40 791.52 793.05 793.47 813.91 811.74 820.41 804.13 822.35 824.15 819.81 832.31 824.42 837.51 837.98 843.62 849.02 846.23 853.13 857.44 850.39 868.17 858.95 866.90 871.04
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

Every source scanned without an error. The indexer had scanned all five and published the catalog 238.4 ms
after it started.

The Start menu entries are there: 48 from the user's Start menu and 58 from the common one. A
catalog entry counts under the source of the item it was built from. The catalog holds fewer entries than the
sources hold items because items are filtered (REQ-21, REQ-22) and items with one display name and target are
one entry (REQ-24); most desktop shortcuts duplicate a Start menu one.

**Shortcuts that disagree.** 8 entries stand for shortcuts with one display name and target that differ
in arguments or start directory: for example, a browser's Start menu shortcut and its desktop shortcut differ
only in an argument naming where they were started from. That is the seventh open question in
`specs/GAPS.md`. Such an entry is built, shown and searchable like any other. Before commit `0352f2e` the
catalog build stopped at the first such pair and the indexer thread ended, so on this machine the Start menu
entries were missing and later changes were not picked up.

The code owner answered the seventh question on 2026-12-04: such an entry launches the shortcut of the first
source in the order user Start menu, common Start menu, user desktop, public desktop, for "open" and "run as
administrator" alike (commit `a23e829`). The answer does not cover disagreeing shortcuts inside that first
source, so only those entries still stop at a launch, show a notice and launch nothing (section 6). The
launcher's scanner and indexer ran again on this machine's real sources, read only, on commit `a23e829`
(`FT_MEASURE_ONLY=REAL`): the same item counts as in the table above and 160 entries. 8 names with one target
have shortcuts that disagree; the source order decides 7 of them, and **1 entry still reaches the stop**, its
disagreeing shortcuts being in one source. The same run measured PERF-05 on the real sources again: 847.59 /
901.54 / 905.02 ms (p50 / p95 / max), inside the declared 10 s.

The measured launcher ran on the same sources. Its log held no scan problem and no caught panic after the
time given in the raw values.

## 4. Vectors of sections 4.1 to 4.11

Where each vector runs. **core**: `crates/ft-launcher-core/tests/vectors.rs`, one test named by the id (`m_01`
for M-01), plus `tests/prefixes.rs` for every prefix of the M, H, R and L queries. **headless**:
`crates/ft-launcher-win/tests/headless.rs`, real files and the real indexer without a window. **desktop**:
`tests/desktop.rs`, the real launcher window driven with injected input. All three suites passed on Rust 1.85.0;
the desktop suite passed ten runs in a row (section 8).

The catalog CAT-A of section 4.1 is built and checked by `cat_a_catalog` (core). `all_spec_vectors_with_probes_active_reach_no_marker` runs every core vector in one go.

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

Every entry in the file is `Status: open`, because the file changes only with the spec. The code stops at each
open question with a marker in its own function; a stop reached while building the view shows the unresolved
state, others cost the one action (section 3 of the design).

| Entry | Subject | State |
| --- | --- | --- |
| 1st | Common reading of a multi-reading character inside a word | Answered by the code owner on 2026-12-03 and implemented (the first listed reading, except in the word table); waits for the spec amendment. |
| 2nd | ASCII spelling of ü in a reading | Open. The search stops when the answer would change the results. |
| 3rd | Whether a case or letter-digit change starts an English word | Open. Stops as the 2nd. |
| 4th | Whether initials or readings may start after the beginning of the name | Answered on 2026-12-03 and implemented (from the start only); waits for the amendment. |
| 5th | Pinned and recent system entries while "search local apps" is off | Open. The empty view stops only when the two answers would list different entries. |
| 6th | Level of a whole-name match through removed spaces or readings | Open. Stops when the answer would change the order. |
| 7th | Which arguments and start directory a launch uses for one entry whose shortcuts (same name and target) disagree on them | Answered by the code owner on 2026-12-04 and implemented in `a23e829` (the shortcut of the first source, in the order user Start menu, common Start menu, user desktop, public desktop); waits for the amendment. The answer does not cover disagreeing shortcuts within that first source, so for those only the stop remains: building the launch request stops, nothing is launched or recorded, the window shows a notice, and "open location" works. On this machine 1 entry still reaches it (section 3). |
| 8th | `.com`, `.bat` and `.cmd` targets and "run as administrator" | Answered on 2026-12-03 and implemented (they count); waits for the amendment. |
| 9th | Remember-position mode before any drag | Answered on 2026-12-03 and implemented (the WIN-07 fallback); waits for the amendment. |
| 10th | "Open location" for a protocol entry | Open. The menu action stops for such an entry. |
| 11th | Aliases and history of a removed user item that is added back | Open. Adding the same path back stops before anything changes. |
| 12th | Start directory of a `.com`, `.bat` or `.cmd` user item | Answered on 2026-12-03 and implemented (its own folder); waits for the amendment. |
| 13th | Whether a digit run in a name is English text | Open. Stops as the 2nd. |
| 14th | Whether initials or readings may pass over other text | Open. Stops as the 2nd. |


## 7. Forms, prefix holes and unresolved shares

**Forms.** An entry matches only through a form a requirement states; each form is tried on its own
(`crates/ft-launcher-core/tests/forms.rs`).

| Form | Example | Requirement | Kept |
| --- | --- | --- | --- |
| Q is a contiguous part of N, both folded, white space removed from both; anywhere in N | `chrome` on Google Chrome, `studio c` on Visual Studio Code, `notepad++` | REQ-41, REQ-42, REQ-48, REQ-49 | kept |
| Q is a prefix of the initials of N's English words, N starting with an English word | `vsc`, `vs` on Visual Studio Code; `fbb` on Foo (Beta) Bar | REQ-43 | kept |
| Q is a prefix of the full readings of N's Han characters written together, N starting with a Han character, any reading per character | `weix`, `weixin` on 微信; `wangyiyunyinle` | REQ-44, REQ-47 | kept |
| Q is a prefix of the reading initials of N's Han characters, N starting with a Han character | `wx` on 微信, `wyy` on 网易云音乐 | REQ-45 | kept |
| Q is the whole of a name with Han and English text: each Han run as its full readings or as its reading initials, the other text as written, in N's order | `qqyy`, `qqyinyue` on QQ音乐 | REQ-46 | kept |
| Literal text continuing after word initials | `vcod` on Visual Code, `visualsc` | none | removed |
| A symbol as a word initial; initials or readings starting after the beginning of N | `+b`, `+fb`, `fb` on +foo Bar; `yy` on QQ音乐; `sc` on Visual Studio Code | none (the fourth entry, answered: from the start only) | removed |
| Full readings and initials mixed inside one Han run | `wxin` on 微信, `wangyy` on 网易云音乐 | none | removed |
| A Han character as written together with readings | `微x` on 微信 | none | removed |
| A prefix of a mixed form | `qqy`, `qqyin` on QQ音乐 | none: REQ-46 has no prefix clause | removed |
| English word initials inside a mixed form | `vsdm` on Visual Studio 代码 | none: REQ-46 gives English text as written | removed |
| Reordered input | `xw` on 微信 | REQ-50 | never matched |

**Prefix holes.** `tests/prefixes.rs` types every prefix of every M, H, R and L query. On CAT-A no prefix
reaches a stop. Prefixes that are not a stated form and so find nothing: `qqy` (M-20, H-05), and `qqy`, `qqyi`,
`qqyin`, `qqyiny`, `qqyinyu` (M-21), on QQ音乐. The test lists them and fails if any other prefix finds nothing.

**Unresolved shares.** `crates/ft-launcher-core/examples/unresolved.rs`, release build, rerun on the measured
code. On the 2,000-name benchmark catalog, over every query of one, two and three letters from `a` to `z`:

| Query length | Unresolved | Share | Search p50 / p95 |
| --- | --- | --- | --- |
| 1 letter | 0 of 26 | 0.0 % | 0.86 / 1.03 ms |
| 2 letters | 0 of 676 | 0.0 % | 0.69 / 0.83 ms |
| 3 letters | 0 of 17,576 | 0.0 % | 0.68 / 0.83 ms |

No prefix of a vector query is unresolved. The open questions about the forms are still reachable through
other text, for example `cb` on CAT-A (0.007 ms to reach the unresolved state; a stop and its catch cost 3 to 4
microseconds at p95).

## 8. Final run on Rust 1.85.0

Run on commit `a23e829` (the seventh open question's answer, section 3) with `rustc 1.85.0 (4d91de4e4
2025-02-17)`. The code measured in section 2 is `63e6543`; the ten-run desktop series below was run on it.
The commits after `a23e829` change only `docs/`.

| Check | Command | Result |
| --- | --- | --- |
| Build | `cargo +1.85.0 build --workspace --all-targets`, the same with `--all-features`, and `cargo +1.85.0 build --release --bin finaltools --target-dir target/measure` | all built |
| Workspace tests | `cargo +1.85.0 test --workspace` | 214 passed, 0 failed, 0 ignored |
| Desktop suite | `cargo +1.85.0 test --features desktop-tests --test desktop -- --test-threads=1` | on `a23e829`, 8 runs: the 3 requested runs and 5 more because the first one failed. 7 of 8 had 28 passed, 0 failed (each run 30 to 35 s). The first had 27 passed and 1 failed (37.5 s); which test failed was not captured, because that loop kept only the summary line. The 5 extra runs were logged in full, and all were clean. On `63e6543`, 10 of 10 runs had 28 passed. No launcher or probe process was left after either series. |
| Clippy | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings`, the same with `--all-features`, and the measurement target (`--features desktop-tests --test perf`, which `--all-targets` leaves out because it is not a test that `cargo test` runs) | clean |
| Dependencies | `cargo deny --all-features check licenses sources bans` | bans ok, licenses ok, sources ok |
| Diff scan | `.github/cleanroom/diff-scan.sh <merge base> HEAD` | passed, no findings |
| Lockfile delta | `.github/cleanroom/lock-delta.sh <merge base> HEAD` | 27 crates added since the merge base with main, all from the first phase (the `windows`, `pinyin` and `serde_json` trees); `Cargo.lock` is unchanged by this phase |
| Segment heap | the desktop test `the_launcher_asks_for_the_segment_heap` reads the manifest resource of the built executable | passed in every run above; fails when `build.rs` is removed |
| Open questions | `.github/cleanroom/gap-gate.sh HEAD` | fails as expected: 14 open entries |
| Workspace | `workspace-check.sh` needs `jq`, which this machine lacks; checked by hand with `cargo metadata --no-deps --offline` | three packages, all workspace members; all three path dependencies carry `version = "0.0.0"` |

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
- **The seventh open question, same-source case.** "Open" and "run as administrator" on the 1 entry of
  section 3 whose disagreeing shortcuts are in one source show a notice instead of launching, until the
  answer covers that case. Everything else about that entry works.
- **PERF-07, what is left.** The software renderer's block of about 6.2 MB (section 2a) stays once a long
  result list has been drawn; with the segment heap the full run still ends at 23.1 MB. For the segment heap,
  the probe's range-by-range attribution is less reliable than for the default heap (a range can be counted
  under another heap); `HeapSummary`'s committed figure per heap is the one to read. The probe exists only in
  test builds.
- **One unexplained desktop failure.** On `a23e829`, 1 of 8 desktop runs had one failing test, and its name
  was not kept (section 8). The 7 runs after it passed, so the rate there is 1 in 8; on `63e6543` it was 0 in
  10.
- **Next.** The pull request is open; review fixes as asked, and the spec amendment for the answered entries.

Open questions: the second, third, fifth, sixth, tenth, eleventh, thirteenth and fourteenth entries of
`specs/GAPS.md` are open; the first, fourth, eighth, ninth and twelfth (2026-12-03) and the seventh
(2026-12-04, with its stop kept for shortcuts that disagree within one source) are answered and wait for the
spec amendment. Dependency changes: none; `Cargo.lock` is unchanged. The test feature `desktop-tests` of
`ft-launcher-win` now also turns on three features of the `windows` crate already in the lockfile
(`Win32_System_Ole`, `Win32_System_Memory`, `Win32_System_Diagnostics_ToolHelp`) for the memory probe; the
release build does not use them.
