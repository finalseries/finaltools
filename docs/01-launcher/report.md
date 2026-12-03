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
| Code measured | the launcher built at commit `421b999` (the review fixes; the launcher's code is unchanged since `255858b`); the harness as committed in `886ce0c` |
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

Each timing was taken 32 times (36 for PERF-02) on the fixed code, with the declared values unchanged: one run
for all budgets, and a second run for PERF-04 alone after its first method was found biased (see its method). p95 is the nearest-rank 95th percentile, as the spec measures. All raw values are listed under the
table.

| Budget | Spec limit | Measured: p50 / p95 / max | Result |
| --- | --- | --- | --- |
| PERF-01 hotkey to visible and ready for input | 0.1 s | in front with the input focused: 9.36 / 16.27 / 17.37 ms; first screen frame equal to the final one: 34.60 / 42.48 / 45.94 ms | pass |
| PERF-02 one character to its results | 0.1 s | first screen frame equal to the final one: 29.84 / 36.25 / 38.32 ms | pass |
| PERF-03 Enter to the window gone | 0.1 s | not visible: 1.08 / 1.36 / 1.41 ms; first screen frame without the window: 16.45 / 19.13 / 19.32 ms; the item opened 32 of 32 times | pass |
| PERF-04 start to summon and type | 1 s | 63.79 / 72.62 / 73.59 ms (warm starts) | pass for warm starts; a start right after boot is in section 5 |
| PERF-05 source change to the catalog | declared 10 s | 815.24 / 871.73 / 876.30 ms (a shortcut added to a watched folder, release indexer) | pass on the measured path; **missed on this machine's own sources** while the seventh open question stands (section 3) |
| PERF-06 idle processor use, hidden | declared at most 0.1 % of one logical processor over 600 s, from 60 s after the last hide | 0.000 s of processor time in 600.0 s: 0.0000 % (the counter's step is 15.6 ms, so below 0.003 %) | pass |
| PERF-07 memory, hidden | 30 MB | private bytes: 14.4 MB before the first summon, 26.1 MB after use, 25.7 MB after the idle window (working set 37.8, 60.7, 60.8 MB) | pass |
| PERF-07 memory, shown | 80 MB | private bytes, sampled after each PERF-01 and PERF-02 sample: max 30.07 MB (p50 30.04) | pass |
| PERF-08 20 characters in one burst | every key taken, final result for the whole input | 32 of 32 bursts with all 20 characters in the input box and the final view equal to that of the whole input; last character to that view: 56.50 / 69.14 / 71.68 ms, inside the PERF-02 limit | pass |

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
- **PERF-05.** The release-built indexer (`ft_launcher_win::indexer`) runs on a temporary Start menu folder.
  The time runs from just before a shortcut file is created to the first published catalog that holds it. The
  shortcuts are 2 seconds apart, so the burst cap does not apply. This covers the watched path: the 750 ms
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
launcher: C:/dev/finaltools/target/measure/release/finaltools.exe
catalog: 2000 benchmark user items, 2 test user items, plus what this machine's own sources publish
  log: <time> caught panic in indexer (the catalog build reached an open question)
  log: <time> caught panic in indexer (the catalog build reached an open question)
PERF-07 hidden, never shown: private 14.4 MB, working set 37.8 MB
window: RECT { left: 800, top: 273, right: 1760, bottom: 423 }
one screen capture of the window: 10.13 ms
PERF-01 key-down to shown, in front, input focused: n=32 p50=9.36ms p95=16.27ms max=17.37ms
  raw (ms): 7.59 16.27 8.46 6.39 5.79 6.74 6.78 6.91 9.18 9.36 8.75 7.25 6.41 10.77 11.94 11.18 10.45 10.38 12.58 11.69 9.99 9.13 10.55 7.80 10.90 7.98 11.14 12.73 12.98 11.29 17.37 8.67
PERF-01 key-down to the first screen frame equal to the final one (input box masked): n=32 p50=34.60ms p95=42.48ms max=45.94ms
  raw (ms): 34.30 45.94 37.01 28.59 29.23 28.63 28.83 29.53 35.18 36.35 37.23 30.12 29.52 38.55 39.06 35.23 35.07 32.03 35.30 34.92 38.37 34.96 33.12 34.06 33.81 29.99 36.37 34.60 38.41 34.11 42.48 32.65
PERF-02 character injected to the first frame equal to the final one: n=36 p50=29.84ms p95=36.25ms max=38.32ms
  raw (ms): 33.41 27.90 32.88 30.49 28.44 31.50 28.25 31.91 29.28 29.26 28.38 28.30 29.94 32.94 27.00 29.86 36.25 26.61 30.00 31.37 32.33 30.03 26.00 29.28 27.38 30.00 26.29 29.84 26.97 27.10 30.18 31.61 30.95 28.29 29.57 38.32
PERF-08 query: "微信网易云音乐记事本计算器腾讯会议银行客"
PERF-08 bursts with a character missing or a final view not that of the whole input: 0 of 32
PERF-08 last character injected to the first frame equal to the whole input's view: n=32 p50=56.50ms p95=69.14ms max=71.68ms
  raw (ms): 53.84 50.73 50.66 52.39 55.56 57.87 63.87 64.49 64.66 55.14 63.08 63.83 57.87 66.84 56.50 57.21 65.88 55.50 56.57 49.97 52.69 50.23 51.27 55.35 49.91 65.97 71.68 55.88 66.57 69.14 63.06 55.87
PERF-03 probe opened: 32 of 32
PERF-03 Enter key-down to the window not visible: n=32 p50=1.08ms p95=1.36ms max=1.41ms
  raw (ms): 1.01 0.86 0.88 0.85 0.99 0.99 0.75 0.80 0.77 0.87 1.11 1.08 1.36 1.14 1.20 1.22 1.25 1.20 1.41 1.23 1.22 1.19 0.76 0.85 1.11 1.18 0.86 1.09 0.78 0.83 1.11 1.30
PERF-03 Enter key-down to the first frame that differs from the shown window: n=32 p50=16.45ms p95=19.13ms max=19.32ms
  raw (ms): 14.67 11.83 11.39 15.48 17.15 17.03 14.97 13.77 12.71 12.94 13.01 19.06 18.77 18.36 17.35 18.68 18.38 19.32 19.13 19.01 18.28 18.44 13.29 17.79 14.89 17.58 13.42 11.76 15.06 13.32 16.88 16.45
PERF-07 hidden after use: private 26.1 MB, working set 60.7 MB
PERF-07 shown, private MB, sampled after each PERF-01 and PERF-02 sample: n=68 p50=30.04MB p95=30.07MB max=30.07MB
  raw (MB): 18.68 18.78 18.86 18.86 18.86 18.89 18.89 18.89 18.89 18.89 18.89 18.89 18.91 18.91 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 18.95 30.05 30.05 30.05 30.05 30.07 30.07 30.07 30.07 30.07 30.07 30.07 30.07 30.04 30.04 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.05 30.06 30.06
PERF-06 window started
PERF-06: 0.000 s of processor time in 600.0 s = 0.0000 % of one logical processor
PERF-07 hidden after the idle window: private 25.7 MB, working set 60.8 MB
PERF-07 hidden samples (private MB): 14.4 26.1 25.7 
PERF-05 shortcut created in a watched folder to a published catalog holding it (release indexer): n=32 p50=815.24ms p95=871.73ms max=876.30ms
  raw (ms): 806.22 764.08 767.86 773.40 774.73 783.28 784.21 787.34 806.11 804.83 805.57 806.59 807.39 806.40 815.24 817.96 814.06 842.22 837.14 828.86 838.03 844.70 837.71 842.12 855.92 856.91 862.03 862.25 868.96 866.77 871.73 876.30
done
PERF-04 process start to the hotkey registered, as the log shows it: n=32 p50=37.60ms p95=46.45ms max=46.95ms
  raw (ms): 46.45 35.22 33.25 34.32 32.16 44.05 38.06 38.34 32.24 40.96 40.46 40.19 40.98 38.15 38.47 40.64 37.60 33.62 41.09 38.68 38.69 33.04 46.95 33.94 44.61 28.14 36.38 35.39 35.96 33.53 34.64 37.10
PERF-04 process start to summoned, in front and focused (the hotkey pressed once, right after the log line): n=32 p50=63.79ms p95=72.62ms max=73.59ms
  raw (ms): 73.59 62.75 59.82 63.71 60.05 72.62 66.80 62.96 59.15 66.54 66.18 64.80 64.35 63.79 62.15 69.61 67.29 62.99 65.75 67.14 66.05 57.95 72.44 51.51 69.94 64.02 62.54 60.84 51.19 62.06 60.02 65.56
done (PERF-04 only)
```

## 3. What the catalog held

The search set held the 2,000 benchmark names and the two test items, all of them user items, which come
straight from the user data. The launcher's other sources are this machine's own. On this machine they hold
shortcuts with the same display name and target that differ only in arguments or start directory. For
example, a browser's Start menu shortcut and its desktop shortcut differ only in an argument naming where they
were started from, and several other apps' shortcuts do the same. That is the seventh open question in
`specs/GAPS.md`.

The catalog build stops there, and the indexer thread ends; the log shows `caught panic in indexer` once for
the measured launcher. Successful scans are not logged, so what was published before the stop is not visible
from outside. The user's Start menu folder holds such a pair on its own, so it contributed nothing. The
largest set of the other sources without such a pair holds 158 items by the earlier scan counts. So the search
set held between 2,002 and about 2,160 entries: at least the benchmark size.

The consequence is not a measurement detail. Until that question is answered, the shipped launcher on a
machine like this one shows no Start menu entries and does not refresh. That is why PERF-05 is reported as
missed for this machine's own sources.

## 4. Vectors of sections 4.1 to 4.11

Where each vector runs. **core**: `crates/ft-launcher-core/tests/vectors.rs`, one test named by the id (`m_01`
for M-01), plus `tests/prefixes.rs` for every prefix of the M, H, R and L queries. **headless**:
`crates/ft-launcher-win/tests/headless.rs`, real files and the real indexer without a window. **desktop**:
`tests/desktop.rs`, the real launcher window driven with injected input. All three suites passed on Rust 1.85.0
(section 7).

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
| S-08 | `s_08` |  | `s08_second_start_summons_the_first` | core, desktop | A second start that cannot hand over is tested too: it shows the reason and exits with code 4. |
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
| L-07 | `l_07` |  |  | core; desktop not run | The "search local apps" switch belongs to the settings module; the desktop suite does not drive it. |
| U-01 | `u_01` | `indexer_refreshes_within_the_bound_and_keeps_a_failed_source` |  | core, headless | Temporary source folders, never the real Start menu. |
| U-02 | `u_02` | `indexer_refreshes_within_the_bound_and_keeps_a_failed_source` |  | core, headless | As U-01. |
| U-03 | `u_03` |  |  | core; desktop not run | Needs installing a packaged app (and developer mode for a test package). Steps in section 5. |
| U-04 | `u_04` | `indexer_refreshes_within_the_bound_and_keeps_a_failed_source`, `a_failed_scan_keeps_the_last_good_items` |  | core, headless |  |
| U-05 | `u_05` | `indexer_refreshes_within_the_bound_and_keeps_a_failed_source` | `u05_summon_and_type_right_after_start` | core, headless, desktop |  |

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
| 7th | Shortcuts with the same name and target but different arguments or start directory | Open. The catalog build stops. **On this machine real shortcuts reach it** (section 3): a browser's Start menu and desktop shortcuts, and several other apps' shortcuts, differ only in their arguments or start directory. The indexer then ends at the first build that holds such a pair, so the system sources are not searchable and later changes are not picked up until the question is answered. This will happen on most machines. |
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

Run after the measurements and the report's numbers, on the commit holding them, with `rustc 1.85.0
(4d91de4e4 2025-02-17)`.

| Check | Command | Result |
| --- | --- | --- |
| Build | `cargo +1.85.0 build --workspace --all-targets`, the same with `--all-features`, and `cargo +1.85.0 build --release --bin finaltools` | all built |
| Workspace tests | `cargo +1.85.0 test --workspace` | 207 passed, 0 failed, 0 ignored |
| Desktop suite | `cargo +1.85.0 test --features desktop-tests --test desktop -- --test-threads=1` | 25 passed, 0 failed |
| Clippy | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings`, the same with `--all-features`, and the measurement target (`--features desktop-tests --test perf`, which `--all-targets` leaves out because it is not a test that `cargo test` runs) | clean |
| Dependencies | `cargo deny --all-features check licenses sources bans` | bans ok, licenses ok, sources ok |
| Diff scan | `.github/cleanroom/diff-scan.sh <merge base> HEAD` | passed, no findings |
| Lockfile delta | `.github/cleanroom/lock-delta.sh <merge base> HEAD` | 27 crates added since the merge base with main, all from the first phase (the `windows`, `pinyin` and `serde_json` trees); `Cargo.lock` is unchanged by this phase |
| Open questions | `.github/cleanroom/gap-gate.sh HEAD` | fails as expected: 14 open entries |
| Workspace | `workspace-check.sh` needs `jq`, which this machine lacks; checked by hand with `cargo metadata --no-deps --offline` | three packages, all workspace members; both path dependencies carry `version = "0.0.0"` |

## 9. Not verified, and next

- **Not measured here.** PERF-04 right after a reboot; PERF-05 for a real change to the packaged apps; anything
  on more than one monitor. Steps for each are in section 5.
- **Desktop parts not run.** D-02 to D-05 and D-07 to D-11 (one monitor, or changes to the operator's
  system); the M2 part of D-06; O-02 and O-04 (they would start programs the tests could not close as their
  own); O-06 and O-07 (the system's consent prompt); U-03 (installing a package); L-07. Their core tests
  ran.
- **Substitutes.** S-05 clicks another application's window instead of blank desktop. S-10 checks the window
  styles that decide it, not the taskbar and Alt+Tab list themselves.
- **Failure paths not exercised.** Some failure paths cannot be triggered without a fault hook, so they are
  checked by reading the code only: the indexer's wake event failing to be created, and a failed wait on its
  handles; the pointer moving onto another monitor between the hotkey press and its handling; a window setup
  failing halfway; and the render target failing to resize.
- **The seventh open question.** Its answer decides whether the shipped launcher works on machines like this
  one (section 3). It is the most urgent of the open entries.
- **Next.** Review fixes, if any, then the push and the pull request, on the lead's word.

Open questions: the second, third, fifth, sixth, seventh, tenth, eleventh, thirteenth and fourteenth entries of
`specs/GAPS.md` are open; the first, fourth, eighth, ninth and twelfth are answered and wait for the spec
amendment. Dependency changes: none.
