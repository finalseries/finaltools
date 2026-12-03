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
| Code measured | the launcher and the harness at commit `5597890`; the commits after it change only `docs/` |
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
| PERF-01 hotkey to visible and ready for input | 0.1 s | in front with the input focused: 8.80 / 11.91 / 12.45 ms; first screen frame equal to the final one: 36.34 / 37.90 / 45.44 ms | pass |
| PERF-02 one character to its results | 0.1 s | first screen frame equal to the final one: 29.60 / 38.27 / 40.08 ms | pass |
| PERF-03 Enter to the window gone | 0.1 s | not visible: 1.13 / 1.70 / 2.06 ms; first screen frame without the window: 17.30 / 19.18 / 19.21 ms; the item opened 32 of 32 times | pass |
| PERF-04 start to summon and type | 1 s | 62.77 / 80.24 / 117.27 ms (warm starts) | pass for warm starts; a start right after boot is in section 5 |
| PERF-05 source change to the catalog | declared 10 s | a watched folder alone: 820.17 / 865.70 / 873.84 ms; this machine's real sources with a watched folder in the user desktop's place: 816.12 / 867.08 / 870.13 ms (release indexer) | pass, on this machine's own sources too |
| PERF-06 idle processor use, hidden | declared at most 0.1 % of one logical processor over 600 s, from 60 s after the last hide | 0.000 s of processor time in 600.0 s: 0.0000 % (the counter's step is 15.6 ms, so below 0.003 %) | pass |
| PERF-07 memory, hidden | 30 MB | private bytes: 16.6 MB before the first summon, 37.9 MB after use, 37.4 MB after the idle window (working set 39.6, 82.1, 82.2 MB) | **missed** after use (see below) |
| PERF-07 memory, shown | 80 MB | private bytes, sampled after each PERF-01 and PERF-02 sample: max 42.61 MB (p50 40.71) | pass |
| PERF-08 20 characters in one burst | every key taken, final result for the whole input | 32 of 32 bursts with all 20 characters in the input box and the final view equal to that of the whole input; last character to that view: 62.89 / 71.94 / 74.25 ms, inside the PERF-02 limit | pass |

**PERF-07 hidden is missed.** The earlier report's 26.1 MB was measured while the indexer had stopped, so this
machine's real entries were missing from the catalog and never shown. With them, the hidden launcher holds
37.9 MB after use. Where it goes, from shorter runs of the same harness (3 samples each, so a few MB lower
than the full run) with one part turned off in a scratch build that was not committed:

| Run | Before the first summon | After use |
| --- | --- | --- |
| as shipped | 16.4 MB | 35.9 MB |
| icons not extracted | 14.2 MB | 32.3 MB |
| packaged apps off | 13.9 MB | 32.1 MB |
| every system source off | 7.6 MB | 27.8 MB |

So scanning the Start menu and desktop folders through the shell keeps about 4 to 6 MB, the packaged apps about
2.5 to 4 MB, the icons about 3.6 MB, and showing the window and typing adds about 20 MB whatever the sources
hold. None of the parts turned off accounts for the excess alone, and what the 20 MB of use consists of was not
broken down further. Bringing it under 30 MB needs a design decision (section 9).

**A regression found and fixed during this measurement.** The first full run on the corrected indexer (commit
`3228429`) gave PERF-02 a p95 of 212.31 ms and PERF-08 a p95 of 421.69 ms, every third burst late. The cause:
a shown window has its unwatched sources rescanned every 5 seconds, each rescan sent a catalog even when nothing
had changed, and each catalog made the window prune its icon cache by making the key of all 2,000 user items
once per cached icon (1.2 ms per icon in the release build). Before this task the indexer had stopped, so no
rescan ever ran. Fixed in `5597890`: the keys are made once per catalog, and a rescan that changes nothing sends
nothing; each fix has a test that fails without it. The table above is the run after the fix.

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
  line: 37.60 / 46.45 / 46.95 ms. These are warm starts: the files are in the system's cache, which a start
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
- **Screen captures.** One capture of the window takes 10.56 ms on this machine. Frame times therefore carry
  up to about 10 ms of sampling step, plus the compositor's frame delay, and are upper bounds of when the
  pixels were on screen.

**Raw values (ms unless stated).**

```text
launcher: target/measure/release/finaltools.exe
catalog: 2000 benchmark user items, 2 test user items, plus what this machine's own sources publish
real source StartMenuUser: ok, 56 items (233.2 ms)
real source StartMenuCommon: ok, 80 items (136.6 ms)
real source DesktopUser: ok, 29 items (56.2 ms)
real source DesktopCommon: ok, 14 items (20.8 ms)
real source PackagedApps: ok, 48 items (225.4 ms)
real sources: every source scanned and the catalog published after 238.4 ms; 160 entries
  catalog entries from StartMenuUser: 48 (Fresh)
  catalog entries from StartMenuCommon: 58 (Fresh)
  catalog entries from DesktopUser: 4 (Fresh)
  catalog entries from DesktopCommon: 2 (Fresh)
  catalog entries from PackagedApps: 48 (Fresh)
  entries whose shortcuts disagree on arguments or start directory: 8 (built, shown and searchable; only their launch stops)
PERF-04 process start to the hotkey registered, as the log shows it: n=32 p50=35.02ms p95=52.90ms max=88.33ms
  raw (ms): 88.33 36.43 39.02 39.06 35.84 33.99 52.90 32.45 37.84 32.44 31.71 35.68 41.49 34.37 33.90 32.70 33.47 31.56 40.35 35.61 33.50 33.47 33.49 33.58 35.06 32.02 35.09 35.02 34.13 35.73 41.07 36.82
PERF-04 process start to summoned, in front and focused (the hotkey pressed once, right after the log line): n=32 p50=62.77ms p95=80.24ms max=117.27ms
  raw (ms): 117.27 62.77 66.29 66.92 68.34 60.55 80.24 59.92 65.42 59.01 60.04 65.36 67.90 62.42 62.27 62.35 62.11 59.77 69.36 62.73 78.54 62.05 51.45 60.68 63.38 61.93 63.32 62.82 61.27 63.64 67.52 64.01
launcher log after 5.7 s: 0 scan problem or panic lines
PERF-07 hidden, never shown: private 16.6 MB, working set 39.6 MB
window: RECT { left: 800, top: 273, right: 1760, bottom: 423 }
one screen capture of the window: 10.56 ms
PERF-01 key-down to shown, in front, input focused: n=32 p50=8.80ms p95=11.91ms max=12.45ms
  raw (ms): 11.48 9.95 8.00 10.53 11.91 9.01 7.20 12.45 8.39 9.37 7.95 9.03 8.86 10.18 8.82 8.80 8.04 7.62 8.43 8.01 9.13 7.52 8.76 9.78 7.79 8.45 9.10 9.27 7.90 9.89 8.20 8.31
PERF-01 key-down to the first screen frame equal to the final one (input box masked): n=32 p50=36.34ms p95=37.90ms max=45.44ms
  raw (ms): 36.34 34.22 35.30 35.63 35.89 35.69 32.58 35.49 35.91 36.72 36.58 37.90 35.78 35.96 37.20 37.02 37.47 35.87 37.00 37.03 35.83 36.79 36.37 36.75 36.62 37.28 35.95 37.17 35.64 45.44 34.84 37.47
PERF-02 character injected to the first frame equal to the final one: n=36 p50=29.60ms p95=38.27ms max=40.08ms
  raw (ms): 27.78 25.98 30.77 29.60 29.95 26.58 26.78 33.09 28.73 26.33 30.66 28.16 30.94 30.31 31.89 26.92 26.82 30.40 29.23 29.74 25.54 30.43 28.06 31.71 30.88 27.41 26.85 31.40 38.27 40.08 30.17 29.72 28.23 30.12 28.96 26.34
PERF-08 query: "微信网易云音乐记事本计算器腾讯会议银行客"
PERF-08 bursts with a character missing or a final view not that of the whole input: 0 of 32
PERF-08 last character injected to the first frame equal to the whole input's view: n=32 p50=62.89ms p95=71.94ms max=74.25ms
  raw (ms): 68.53 70.68 68.47 61.38 68.86 58.10 55.89 60.20 58.02 58.97 52.64 63.76 55.20 65.47 57.96 55.84 55.13 74.25 63.60 71.94 70.32 64.49 62.89 63.84 55.40 54.61 52.08 63.26 53.33 63.55 64.48 65.67
PERF-03 probe opened: 32 of 32
PERF-03 Enter key-down to the window not visible: n=32 p50=1.13ms p95=1.70ms max=2.06ms
  raw (ms): 1.41 0.99 0.99 1.08 1.25 1.35 1.26 1.00 0.92 0.91 1.40 1.42 1.13 1.24 1.06 1.26 1.29 0.89 0.86 1.65 1.03 1.01 1.09 2.06 1.70 1.21 1.25 1.12 1.18 1.08 1.05 1.24
PERF-03 Enter key-down to the first frame that differs from the shown window: n=32 p50=17.30ms p95=19.18ms max=19.21ms
  raw (ms): 19.09 18.95 18.18 16.17 16.01 17.47 16.51 11.87 18.26 17.62 17.31 17.48 17.30 16.95 15.92 16.66 18.05 17.20 13.10 19.21 17.97 17.79 17.30 17.89 16.30 16.80 16.36 18.08 19.18 16.94 16.79 14.85
PERF-07 hidden after use: private 37.9 MB, working set 82.1 MB
PERF-07 shown, private MB, sampled after each PERF-01 and PERF-02 sample: n=68 p50=40.71MB p95=42.56MB max=42.61MB
  raw (MB): 20.39 20.39 21.67 19.97 21.64 21.96 21.87 21.94 20.17 21.02 20.80 21.85 21.59 22.41 23.62 19.93 21.79 21.45 20.59 21.21 22.76 24.24 22.11 23.79 22.71 21.68 23.75 25.00 25.00 25.00 21.09 23.66 42.60 42.60 42.61 42.55 42.55 42.55 42.55 42.55 42.55 42.55 42.55 42.55 42.55 42.55 42.56 42.56 42.56 42.56 42.56 42.56 42.56 42.56 42.56 42.56 42.56 42.56 40.39 40.71 40.71 40.71 40.71 40.71 40.71 40.71 40.72 40.72
PERF-06 window started
PERF-06: 0.000 s of processor time in 600.0 s = 0.0000 % of one logical processor
PERF-07 hidden after the idle window: private 37.4 MB, working set 82.2 MB
PERF-07 hidden samples (private MB): 16.6 37.9 37.4 
PERF-05 shortcut created in a watched folder to a published catalog holding it (release indexer): n=32 p50=820.17ms p95=865.70ms max=873.84ms
  raw (ms): 775.67 769.67 778.45 778.60 779.86 779.26 781.01 788.86 795.09 796.05 802.30 806.30 811.17 815.54 820.17 821.16 813.74 822.58 823.95 822.85 833.21 850.88 843.96 840.45 854.33 850.92 851.84 855.83 865.70 855.57 865.47 873.84
PERF-05 on the real sources: 156 entries at the start, 4 of them with disagreeing shortcuts
PERF-05 on this machine's real sources (read only) plus a watched temporary folder in the user desktop's place: shortcut created to a published catalog holding it (release indexer): n=32 p50=816.12ms p95=867.08ms max=870.13ms
  raw (ms): 781.23 777.75 771.06 772.35 772.64 781.45 782.30 792.89 789.69 792.31 804.58 812.75 800.63 814.35 815.82 816.12 821.96 818.22 819.54 837.39 832.27 830.67 843.05 848.14 856.40 858.70 844.97 850.67 853.40 854.98 867.08 870.13
done
```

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
`specs/GAPS.md`. Such an entry is now built, shown and searchable like any other; only a launch of it ("open" or
"run as administrator") stops, shows a notice and launches nothing (section 6). Before this change the catalog
build stopped at the first such pair and the indexer thread ended, so on this machine the Start menu entries
were missing and later changes were not picked up.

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
| 7th | Which arguments and start directory a launch uses for one entry whose shortcuts (same name and target) disagree on them | Open. The entry is built, shown and searchable (REQ-24). Only building its launch request stops: nothing is launched or recorded, the window shows a notice that this entry's launch depends on an open question, and the program goes on; "open location" works. On this machine 8 entries are such entries (section 3). |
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

Run on commit `5597890`, the code measured in section 2, with `rustc 1.85.0 (4d91de4e4 2025-02-17)`. The
commits after it change only `docs/`.

| Check | Command | Result |
| --- | --- | --- |
| Build | `cargo +1.85.0 build --workspace --all-targets`, the same with `--all-features`, and `cargo +1.85.0 build --release --bin finaltools --target-dir target/measure` | all built |
| Workspace tests | `cargo +1.85.0 test --workspace` | 211 passed, 0 failed, 0 ignored |
| Desktop suite | `cargo +1.85.0 test --features desktop-tests --test desktop -- --test-threads=1`, ten runs in a row | 10 of 10 runs: 27 passed, 0 failed (each run 31 to 35 s) |
| Clippy | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings`, the same with `--all-features`, and the measurement target (`--features desktop-tests --test perf`, which `--all-targets` leaves out because it is not a test that `cargo test` runs) | clean |
| Dependencies | `cargo deny --all-features check licenses sources bans` | bans ok, licenses ok, sources ok |
| Diff scan | `.github/cleanroom/diff-scan.sh <merge base> HEAD` | passed, no findings |
| Lockfile delta | `.github/cleanroom/lock-delta.sh <merge base> HEAD` | 27 crates added since the merge base with main, all from the first phase (the `windows`, `pinyin` and `serde_json` trees); `Cargo.lock` is unchanged by this phase |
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
- **The seventh open question.** Until it is answered, "open" and "run as administrator" on the 8
  entries of section 3 show a notice instead of launching. Everything else about those entries works.
- **PERF-07 hidden (missed).** 37.9 MB against 30 MB (section 2). Ways to bring it down, each a design
  decision for the lead: scan the sources and extract icons in a short-lived helper process, so the shell and
  packaged-app code never stays in the launcher (about 12 MB by the table in section 2); find which part of the
  20 MB that showing and typing add can be given back while hidden (the design's second spike found that
  releasing the render target alone does not lower private memory); or a change to the budget, which is the
  code owner's.
- **Next.** The lead's decision on PERF-07, review fixes if any, then the push and the pull request, on the
  lead's word.

Open questions: the second, third, fifth, sixth, seventh, tenth, eleventh, thirteenth and fourteenth entries of
`specs/GAPS.md` are open; the first, fourth, eighth, ninth and twelfth are answered and wait for the spec
amendment. Dependency changes: none.
