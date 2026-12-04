# 01-launcher: design as built

This is how the launcher module is built from `specs/01-launcher.md`. It names requirements (REQ, PERF, WIN)
and vectors (M-01, R-04 and so on) by the ids the spec gives them. Questions the spec does not answer are in
`specs/GAPS.md`; this document refers to them by their position in that file and does not repeat their ids.
The code owner answered all fourteen. The code follows every answer and has no stop left. The entries stay
`Status: open` in the file until the spec is amended. Where an answer left a detail open, the lead ruled on it
on the third review, applying the answers and the code owner's principle that what no requirement states does
not match; those rulings are marked as the lead's below, and the code owner confirmed all of them on
2026-12-04 ("三項都同意，維持現況": agrees with all three, keep them as they are).

**Spec final v2.** PR #4 (merged to `main` as `a548c3d` on 2026-12-04) amended the spec with REQ-78 to REQ-88
and the vectors of sections 4.12 and 4.13, and marked all fourteen entries `Status: resolved`, each with the
requirement that answers it (the last column below). The gap gate passes. Where this document says "the code
owner's answer", the requirement now states it. Read against the amended text, the matcher differed in two
points of REQ-82 and REQ-83, fixed in `1e1ea28` (section 3, "Spec final v2").

**The fifteenth to seventeenth entries; spec final v3.** Three details spec final v2 left open were put to the
code owner, who answered them on 2026-12-04. Spec final v3 (PR #7, merged to `main` as `db5fc45`) states the
answers as REQ-89 to REQ-91, amends REQ-46, REQ-81, REQ-86 and the paragraph before the 2.5 table, adds the
vectors of section 4.14, and marks entries 15 to 17 resolved. All seventeen entries are resolved and the gap
gate passes. Two details were first built as the lead's rulings: a run is typed whole or left out whole,
between two units and after the last unit. The code owner accepted both on 2026-12-04, and they are now
REQ-89 and REQ-90.

| Entry | Answer, as built | Answered | Commit | Requirement (final v2) |
| --- | --- | --- | --- | --- |
| 1st | The common reading outside the word table is the first one the reading data lists (section 3) | 2026-12-03 | `9eb65be` | REQ-84 |
| 2nd | A reading's ü may be typed as `v`, `u` or `ü` (section 3) | 2026-12-04 | `b80b571` | REQ-85 |
| 3rd | Lower to upper case, and a letter-digit change either way, start an English word (section 3) | 2026-12-04 | `ee4ae38` | REQ-81 |
| 4th | Initials and readings match from the start of the name only (section 3) | 2026-12-03 | `fddfac0` | REQ-82 |
| 5th | With "search local apps" off, pinned and recent system entries are hidden and their records kept (section 4) | 2026-12-04 | `e089016` | REQ-87 |
| 6th | A whole-name match through removed spaces or readings is at the prefix level (section 3) | 2026-12-04 | `ddf529f` | REQ-86 |
| 7th | Disagreeing shortcuts: the first source's, then the one whose shortcut path sorts first (section 2) | 2026-12-04 | `a23e829`, `d3df718` | REQ-79 |
| 8th | `.com`, `.bat` and `.cmd` targets count for "run as administrator" (section 4) | 2026-12-03 | `e23c5b7` | REQ-88 |
| 9th | Remember-position mode before any drag centres on the primary work area as it is at each summon and writes nothing; the first drag writes the first position (section 4) | 2026-12-03; writing nothing before the first drag is the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | `c9e6045`, `67e6f74` | REQ-78 |
| 10th | A protocol entry's menu has no "open location" (section 4) | 2026-12-04 | `883f82a` | REQ-76 |
| 11th | Removing a user item deletes its aliases and history; adding it back is a new entry, which a launch of the old one does not teach (sections 2 and 4) | 2026-12-04; the late launch is the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | `f7cc145`, `b184941` | REQ-80 |
| 12th | A `.com`, `.bat` or `.cmd` user item starts in its own folder (section 4) | 2026-12-03 | `e23c5b7` | REQ-73 |
| 13th | A run of the digits 0 to 9 is an English word; English letters are A to Z (section 3) | 2026-12-04; digits 0 to 9 and letters A to Z are the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | `55e3223`, `df075e8` | REQ-81 |
| 14th | Initials and readings pass over Unicode punctuation, symbols and white space between their units, and over nothing else (section 3) | 2026-12-04; which characters are passed over, and that every other one stops a match, is the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | `904bf8e`, `df075e8` | REQ-83 |
| 15th | In the mixed form a run of punctuation and symbols between two units is passed over or typed whole as written, each run on its own (section 3) | 2026-12-04: the present behaviour stays; the run as a whole, first the lead's reading, accepted by the code owner on 2026-12-04 | this pull request (no change) | REQ-89 |
| 16th | In the mixed form the characters after the last unit, whatever their class, may be left out of Q or typed as written; one run, left out or typed whole (section 3) | 2026-12-04; the run as a whole, first the lead's ruling, accepted by the code owner on 2026-12-04 | this pull request | REQ-90 |
| 17th | An English letter is A to Z, a to z or their full-width forms, judged as written; the Kelvin sign and the long s are not (section 3) | 2026-12-04 | this pull request | REQ-91 (REQ-81 amended) |

`ad17a9e` then removed what only the stops needed: the unresolved view and the unresolved launch notice, their
texts, and the example that measured unresolved shares. The lead's rulings on the third review about the 9th, 11th,
13th and 14th entries, confirmed by the code owner on 2026-12-04, are built in the later commits listed; `4b7582d` changed how the matcher works, not what it
matches (section 3, cost), and `817dee5` added one flag to the index there.

Inputs: `specs/`, this repository, the crates in `Cargo.lock`, and reference documentation for the Windows API
and for those crates.

## 1. Shape

One Cargo workspace, three packages, four direct dependencies.

| Package | What it holds | Depends on |
| --- | --- | --- |
| `finaltools` (root, the executable) | single-instance check, wiring, thread start-up, the message loop | the two crates below |
| `crates/ft-launcher-core` | every decision that needs no operating-system call: text folding, readings, name analysis, the matcher, ranking and learning, catalog building and dedupe, source filters, user items and aliases, settings, pinned and recent lists, placement geometry, layout, the session state machine, file formats. `#![forbid(unsafe_code)]`. Builds and tests on any OS | `pinyin`, `serde`, `serde_json`, `unicode-general-category` |
| `crates/ft-launcher-win` | everything that calls Windows: window, input box, drawing, hotkey, monitors, shortcut and packaged-app sources, change watching, icons, launching, menus and prompt, storage, single instance | `ft-launcher-core`, `windows` |

Internal path dependencies carry `version = "0.0.0"`, because `deny.toml` denies wildcard versions. The
workspace uses resolver 3 and `rust-version = "1.85"`, the toolchain the gate runs.

## 2. Data

- **Entry identity.** An `EntryKey` is a string that survives rescans and restarts: the resolved target path
  plus display name for a shortcut, the URL plus display name for an app-protocol shortcut, the application id
  for a packaged app, the path for a user-added item. Pins, recents, history and aliases refer to
  entries by this key. A result row holds the entry itself (shared with the snapshot), never an index that a
  newer snapshot could invalidate.
- **Path identity.** `PathKey` is a pure string form of a Windows path: separators unified, `.` and `..`
  resolved, repeated and trailing separators dropped, a verbatim prefix removed, letters upper-cased one by one.
  It decides REQ-24 "same target" (SRC-12) without touching the disk.
- **Catalog.** Each source scan returns raw items. A `CatalogBuilder`, owned by one indexer thread, keeps the
  last good items per source; a failed or timed-out scan keeps the previous ones (REQ-27). A scan that meets
  any error partway is a failed scan, never a shorter list published as a success. The one exception is a
  single shortcut file that cannot be read: the scan is then partial, that file keeps the item it gave before
  (a file never read before adds nothing), the other files are taken as read, and the source counts as stale
  and is tried again on the retry schedule. Each build filters
  (REQ-21, REQ-22), dedupes (REQ-24), analyses names and publishes an immutable `Arc<CatalogSnapshot>`. The UI
  thread only ever reads a snapshot. A scan that leaves a source's items and health as they were publishes
  nothing (a build that failed is built again at the next scan), so the timed rescans of a shown window cost
  the UI thread nothing. On a new snapshot the UI thread rebuilds its search set and prunes the icon cache;
  the pruning makes each user item's key once per snapshot, so it is one lookup per cached icon.
- **Dedupe.** Items group by (display name, target identity). Two display names are the same only when they
  are the same string: REQ-24 compares names as shown, and folding is for matching a query (REQ-41), so `A`
  and `Ａ`, or `Foo` and `foo`, stay two entries. One entry per group, chosen by source order and then path, so
  the choice is the same every time. Entries that share a name but not a target get a detail line (the path)
  so the user can tell them apart (SRC-11). The entry is built from the chosen shortcut, and "open" and "run
  as administrator" both hand that shortcut file to the shell, so its own arguments and start directory apply.
  That choice is also what the code owner answered on 2026-12-04 for grouped shortcuts that disagree on
  arguments or start directory (the seventh entry). The shortcut of the first source in the order user Start
  menu, common Start menu, user desktop, public desktop is launched; that is the `SourceId` order. Within that
  source, the one whose shortcut file path sorts first is launched. The answer does not name the comparison.
  The code uses the one the catalog already uses for path identity: `PathKey` (separators unified, letters
  upper-cased), compared as strings, ascending. So `c:\menu\A.lnk` comes before `C:\Menu\b.lnk`. That
  comparison is the implementer's choice. Shortcuts of later sources never matter.
- **User data.** User items, aliases, the pinned list (its order is the display order), the recent list (most
  recent first, no duplicates), usage history, and the remembered position. History counts successful opens
  per (folded query, entry) and in total, with a logical clock for "most recent". History is not capped:
  dropping a pair would change the order of a query the user did not touch (REQ-56). Counters saturate, and on
  load the clock is raised to the latest recorded open, so stored extremes cannot overflow or reorder.
- **Removed user items.** Removal takes the item out of the catalog, the pinned and the recent areas (REQ-31).
  As the code owner answered on 2026-12-04 (the eleventh entry), it also deletes the item's aliases and usage
  history. Adding the same path again gives a new entry with no aliases and no history. Nothing is kept for a
  removed item. A stored user data file from before this answer may still carry a field with such data. It
  loads without error, the field is dropped, and the next save does not write it.
- **Settings.** Hotkey, summon position, input retention, search local apps, show recents, pinned and recent
  limits (REQ-60). Changes apply without a restart.

Files are JSON with a version field, in a data folder that defaults to the per-user local application data
folder and can be overridden on the command line (tests always override it). A file that does not parse is
set aside and replaced by defaults; start-up never fails on it. A file that exists but cannot be read is never
replaced: the program starts from defaults, and the first successful save sets the old file aside under
another name before writing. Saves go to a writer thread that holds at most the newest snapshot of each file;
a failed write keeps that snapshot pending and is tried again after 1 second, doubling up to 60 seconds, and
once more at shutdown.

## 3. Matching and ranking

**Folding (REQ-41).** Full-width letters and digits (U+FF10 to U+FF19, U+FF21 to U+FF3A, U+FF41 to U+FF5A)
map to ASCII, then lower case. Nothing else is mapped: a full-width symbol is not its ASCII form (REQ-49). The
query also drops all white space (REQ-48), and leading and trailing white space does not count for an exact
match.

**Names.** A name is analysed once: its folded text with white space removed (with a map back to the displayed
characters), and its characters that are not white space, each in one class after REQ-41 folding. The classes are the
lead's ruling on the third review, applying the answers and the principle that what no requirement states does
not match; the code owner confirmed them on 2026-12-04:

| Class | Characters | Initials and readings |
| --- | --- | --- |
| Han | the characters the reading data gives a reading for, and CJK ideographs without one | read (one without a reading ends a reading match) |
| English letter | `A` to `Z`, `a` to `z` and their full-width forms, judged on the character as written in N (REQ-81, REQ-91) | start and continue words |
| Digit | `0` to `9` once folded (also full-width) | start and continue words |
| Skippable | Unicode punctuation (`P*`), Unicode symbols (`S*`); white space, which is not kept as a character | passed over |
| Other | everything else: letters of other scripts, Latin letters with a diacritic, letters that only fold to `a` to `z` such as the Kelvin sign U+212A, the long s U+017F, other numbers (fractions, circled numbers, other scripts' numerals), combining marks, format characters such as U+200B, controls, unassigned code points | not passed over: the match stops there |

**English letters (REQ-91; the seventeenth entry, answered on 2026-12-04).** Which characters are English letters is judged on the
character as written in N, not on its folded form: the Kelvin sign (U+212A) folds to `k` but is not an English
letter, and neither is the long s (U+017F). Both are Other characters, so they start no word and stop
initials, readings and the mixed form (REQ-81 to REQ-83): `kt` does not find "Kelvin Tools" written with the
Kelvin sign, and `kyy` does not find K音乐. The answer is about classes only. Literal matching (REQ-42) and the query's
folding (REQ-41) are unchanged: both sides are folded with full-width mapping then lower-case mapping, so the
Kelvin sign is `k` on either side (`k` and `kelvin` find "Kelvin Tools" literally, and a Kelvin sign typed in
Q is a `k` for every form), while the long s stays `ſ` (lower case of itself; `s` does not find it, `ſ` does).

The general categories come from the `unicode-general-category` crate (Unicode 16.0). An English word starts at
an English letter or digit whose previous displayed character is not an English letter or digit. Inside one run of letters and digits, a change from lower to upper case starts a word, and so does a
change between a letter and a digit in either direction; upper case after upper case does not (the third
entry, answered on 2026-12-04). So `CodeBlocks` has the words C and B, `Win10Pro` has W, 1 and P, and
`XMLHttpRequest` has X and R. A run of digits is a word (the thirteenth entry). Its first digit is its
initial under REQ-43, so `vs2` matches Visual Studio 2022. In a REQ-46 mixed form it is text given as
written, so `wx2` matches 微信2.

**Readings.** Each Han character holds its readings without tones and which one is common. As the code owner
answered on 2026-12-03, now REQ-84, the common reading is the first one the reading data lists, except inside a word of
the word table. The reading data (REQ-84 asks for its name and version): pinyin-data 0.15.0
(https://github.com/mozillazg/pinyin-data), as the `pinyin` crate 0.11.0 ships it in `pinyin-data/pinyin.txt`
(its header reads `# version: 0.15.0`). It lists 行 as xíng, háng, héng, xìng, hàng, so X-30's premise holds:
the first listed reading of 行 is xing. The word table holds exactly the two words the vectors fix: 银行 (yin, hang) and 音乐 (yin,
yue). The per-character data lists 行 as xing first and 乐 as le first, which is why the word table exists
(checked in `crates/ft-launcher-core/tests/reading_data.rs`). Every listed reading stays matchable (REQ-47);
the rule only says which one is common. `tests/common_reading.rs` pins it. A reading written with ü may be
typed with `v` or with `u`, and `ü` itself still matches (the second entry, answered on 2026-12-04; REQ-85). So `lv` and
`lu` match 绿, and `nv` and `nu` match 女, in full readings and in their prefixes. Readings that the standard
spelling already writes with `u` (`ju`, `qu`, `xu`, `yu`) are unchanged: `jv` does not match 居. A reading
initial is a consonant or a vowel and never ü, so reading initials are unchanged.

**The forms (REQ-40 to REQ-50).** An entry matches only through a form a requirement states. Each form is tried
on its own; a combination of forms no requirement states is not a match.

| Form | Example | Requirement | Kept |
| --- | --- | --- | --- |
| Q is a contiguous part of N, both folded, white space removed from both; anywhere in N | `chrome` on Google Chrome, `studio c` on Visual Studio Code, `notepad++` | REQ-41, REQ-42, REQ-48, REQ-49 | kept |
| Q is a prefix of the initials of N's English words, N starting with an English word; a word starts after a non-letter-or-digit, at a lower-to-upper change and at a letter-digit change; a digit run is a word | `vsc`, `vs` on Visual Studio Code; `fbb` on Foo (Beta) Bar; `cb` on CodeBlocks; `vs2` on Visual Studio 2022; `2g` on 2048 Game | REQ-43 (third and thirteenth entries) | kept |
| Q is a prefix of the full readings of N's Han characters written together, N starting with a Han character, any reading per character, ü typed as `v`, `u` or `ü` | `weix`, `weixin` on 微信; `wangyiyunyinle`; `lvse`, `luse` on 绿色 | REQ-44, REQ-47 (second entry) | kept |
| Q is a prefix of the reading initials of N's Han characters, N starting with a Han character | `wx` on 微信, `wyy` on 网易云音乐 | REQ-45 | kept |
| The three forms above passing over punctuation, symbols and white space that stand between the words or Han characters they use | `wxw` on 微信·网页版, 微信-网页版, 微信_网页版, 微信 网页版 and 微信，网页版; `fb` on Foo·Bar, Foo-Bar, Foo_Bar, Foo，Bar | REQ-43 to REQ-45 (fourteenth entry) | kept |
| Literal text of the names the rows below remove: any character matches itself | `caf` and `é t` on Café Tools; `½ t` on Office ½ Tools; `ж音` on Ж音乐; `信½` on 微信½; `微` U+0301 on 微 U+0301 信 | REQ-42, REQ-48, REQ-49 | kept |
| Q is the whole of a name with Han and English text: each Han run as its full readings or as its reading initials, the other text (letters and digits) as written, in N's order | `qqyy`, `qqyinyue` on QQ音乐; `wx2`, `weixin2` on 微信2 | REQ-46 (thirteenth entry for digits) | kept |
| The mixed form passing over punctuation, symbols and white space between two of its units | `officezs` on Office·助手, `qqyyplayer` on QQ音乐·Player, `wxpcb` on 微信（PC）版 | REQ-83, which counts REQ-46 among the initials and readings forms (spec final v2; `1e1ea28`) | kept |
| A run of punctuation and symbols between two units of the mixed form typed whole as written, each run on its own | `office·zs` on Office·助手; `office··zs` on Office··助手; `office·zspro` and `officezs·pro` on Office·助手·Pro | REQ-46, REQ-49, REQ-89 | kept |
| The mixed form leaving out the characters after N's last unit, whatever their class, or typing them whole as written | `qqyy` and `qqyy!` on QQ音乐!; `qqyy` and `qqyyé` on QQ音乐é; `qqyy` on QQ音乐 ② | REQ-46, REQ-90, REQ-86 | kept |
| Part of a run of marks between two units typed, the rest passed over | `office·zs` on Office··助手 | none: REQ-89, a run passed over or typed whole | removed |
| Part of the characters after the last unit typed | `qqyy!` and `qqyy?` on QQ音乐!? | none: REQ-90, the run left out or typed whole | removed |
| A character that only folds to an English letter used as one | `kt` on Kelvin Tools and `kyy` on K音乐, each written with the Kelvin sign | none: REQ-91 | removed |
| Initials or readings passing over a character that is neither a word or Han character nor punctuation, a symbol or white space; a name starting with one | `wx`, `weixin` on 微 U+0301 信 and on 微 U+200B 信; `o½t` on Office ½ Tools; `ct` on Café Tools; `ét` on Ébène Tools | none (the lead's ruling on the third review, about the 13th and 14th entries; confirmed by the code owner on 2026-12-04) | removed |
| A mixed form for a name whose only non-Han text is not English letters or digits | `жyy` on Ж音乐; `wx½` on 微信½ | none: REQ-46 names English text, and English letters are A to Z by the lead's ruling on the third review, confirmed by the code owner on 2026-12-04 | removed |
| Literal text continuing after word initials | `vcod` on Visual Code, `visualsc` | none | removed |
| A symbol as a word initial; initials or readings starting after the beginning of N | `+b`, `+fb`, `fb` on +foo Bar; `yy` on QQ音乐; `sc` on Visual Studio Code; `wx` on ·微信 | none (the fourth entry: from the start only) | removed |
| Initials, readings or the mixed form on a name that begins with white space, punctuation or a symbol | `wx` on " 微信", `vsc` on " Visual Studio Code", `qqyy` on " QQ音乐", `·qqyy` on ·QQ音乐 | none (REQ-82; matched before `1e1ea28`) | removed |
| The mixed form crossing a character that is neither a unit nor punctuation, a symbol or white space, typed as written | `qq½yy` on QQ½音乐, `caféyy` on Café音乐 | none (REQ-83; matched before `1e1ea28`) | removed |
| Initials or readings passing over a letter, a digit or a Han character | `wxb` on 微信PC版; `qp` on QQ音乐 Player; `wp` on Win10Pro | none (the fourteenth entry) | removed |
| Upper case after upper case as a word start | `xh` on XMLHttpRequest | none (the third entry) | removed |
| More than the first digit of a digit word as its initial | `vs20` on Visual Studio 2022 | none (the thirteenth entry) | removed |
| Full readings and initials mixed inside one Han run | `wxin` on 微信, `wangyy` on 网易云音乐 | none: REQ-44 and REQ-45 each give one kind for the characters, REQ-46 one kind per Han part | removed |
| A Han character as written together with readings | `微x` on 微信 | none | removed |
| A prefix of a mixed form | `qqy`, `qqyin` on QQ音乐 | none: REQ-46 has no prefix clause, unlike REQ-43 to REQ-45 | removed |
| English word initials inside a mixed form | `vsdm` on Visual Studio 代码 | none: REQ-46 gives English text as written | removed |
| Reordered input | `xw` on 微信 | REQ-50 | never matched |

**Passing over symbols (the fourteenth entry, answered on 2026-12-04; which characters, the lead's ruling on the third review, confirmed by the code owner on 2026-12-04).** A match
through initials or readings may pass over Unicode punctuation, Unicode white space and Unicode symbols that
stand between the words or Han characters it uses, and over nothing else: not a letter, a digit or a Han
character, and not a character of the Other class above. So `ct` does not find Café Tools (é ends the
initials), while `caf` finds it literally. White space is never a unit of a name, so it is passed
over in any case. The passed-over characters are not highlighted. This concerns text between the units used.
It does not change the fourth entry: such a match still starts at the beginning of the name, so a name that
begins with a symbol (`·微信`) is not reached by skipping that symbol. The answers left no case at the start
that needed another decision. A symbol typed in the query is still literal (REQ-49): `wx·w` matches 微信·网页版
through no form, and `微信·网` matches it literally.

**Spec final v2 (`1e1ea28`).** Read against REQ-82 and REQ-83, the matcher differed in two points, and no
vector of sections 4.12 and 4.13 showed either. First, a name was checked from its first character that is not
white space, so a name that begins with white space (" 微信") had initials and readings matches, and one that
begins with a symbol had a mixed match when the symbol was typed (`·qqyy` on ·QQ音乐). REQ-82 counts white
space, punctuation and symbols among the characters a name may not begin with; now every form but the literal
one starts at the first displayed character or not at all. Second, the mixed form gave every character that
is not Han as written: it did not pass over punctuation, symbols and white space between its units, and it
crossed any other character typed as written. REQ-83 applies to all initials and readings forms, which the
paragraph before the 2.5 table defines to include the mixed form; now punctuation, symbols and white space
between two units are passed over, and a character of the Other class between two units ends the match.
Typing such a symbol as written stays possible, as before, and so does text after the last unit, which must
be typed as written: neither is settled by the amended text, and both are asked (report, section 10). The
passed-over set is exactly general categories P, S and Z and the White_Space property:
`exactly_punctuation_symbols_separators_and_white_space_are_passed_over` checks every Unicode scalar value.

**Prefix holes.** `tests/prefixes.rs` types every prefix of every M, H, R and L query. Prefixes that are not a
stated form find nothing: `qqy` (M-20, H-05) and `qqy`, `qqyi`, `qqyin`, `qqyiny`, `qqyinyu` (M-21) on QQ音乐,
because REQ-46 has no prefix clause. The answers of 2026-12-04 close none of these holes: they are about other
forms. The test lists them and fails if any other prefix finds nothing.

**Cost.** Nothing that depends only on the name is rebuilt for a query. The index holds each name's folded
text and its classed characters, built once; the word starts are flags on the characters. The matcher walks
those characters in place for every form and allocates only the highlights of a match it returns: there is
no list of initials, Han sequence or mixed runs to build. To know which mark runs a mixed match typed, each
reachable query position carries a link to the last run typed on the way there, in a list the matcher keeps
and reuses, so this allocates nothing per name once warm. The only thing added to the index is one flag per
name, set when it is indexed: whether it has both Han text and an English letter or digit, so the mixed form
does not walk a name it cannot match. The flag sits in the struct's padding: an indexed name takes 88 bytes
before and after, plus its characters at 56 bytes each as before, so stored data does not grow (the PERF-07
hidden figure, measured again, is in the report). Each form stops at the
first character it cannot use, so a one-letter query that matches nothing costs a handful of steps per name
whatever the name's length (`tests/cost.rs` counts them over 4,000 names; `tests/no_rebuild.rs` counts zero
allocations for 15,000 misses, where the earlier code made eleven per name). The literal form stays one
substring search of the folded text.

The readings form and the mixed form keep one set of reachable query positions, each with its fewest
uncommon readings, shared by every way of reaching it. In the mixed form a Han run is crossed with two such
sets, one reading every character in full and one taking one initial per character, so a run is never read
half one way and half the other; they are merged after the run. The work is bounded by the name's length
times the query's length times the longest syllable (times the most readings one character has, a constant
of the data). `tests/cost.rs` checks it on the reviewer's input, built through the public indexed form
because no real character reads as both `a` and `aa`: two runs of k Han characters around a literal `a`, a
query of 3k letters `a`. Doubling k takes 3.9 times the steps (3,721, 14,441, 56,881, 225,761 for k = 20, 40,
80, 160); the earlier search from every start of the second run took 7.0 to 7.7 times (13,176 to 5,310,601).

There is no length limit on names or queries. Measured in a release build
(`crates/ft-launcher-core/examples/bounds.rs`, i7-12700K, on `2e778e3`, worst of each of four runs): 2,000
names of 64 letters searched with `ab` take at most 0.64 to 0.92 ms, with `a` at most 1.31 to 1.76 ms, with
64 letters at most 2.54 to 3.26 ms; one name of 4,096 characters against a query of up to 4,096 characters takes
at most 0.013 ms in Latin and 0.045 ms in Han (one run).

**Highlights (REQ-51).** The literal form marks the characters of the substring, the initials forms the
characters whose initials were used, the readings form the Han characters it read (the last one partly read
included), the mixed form every unit and each mark run that Q typed as written, not a mark run it passed
over (`officezs` on Office·助手 marks all but the dot; `office·zs` marks all of it). An alias hit shows the alias on the second line with its own
highlights (REQ-34). One entry gives one row however many of its names match (REQ-33); its shown name is the
one with the lowest level, then fewest word jumps, earliest start, fewest uncommon readings, display name
before aliases.

**Levels (REQ-55).** `Exact`: the name equals the query after folding, only leading and trailing white space
dropped. `Prefix`: a literal match at the start of the name, or a readings, reading-initials or mixed match.
`InitialsFromStart`: a word-initials match, placed between prefix and inner (implementer's choice). `Inner`: a
literal match starting later. A match that equals the whole name only after removing spaces (`googlechrome` on
Goo gle Chrome), or only through readings (`weixin` on 微信, `qqyinyue` on QQ音乐), is at the prefix level, not
the exact level (the sixth entry, answered on 2026-12-04). Each name of each entry is matched once.

**Order.** Learned entries for this query first (at least the declared count of successful opens with this
exact folded query, more first, then more recent); then the level; then fewer word jumps, earlier start, more
successful opens in total, shorter display name; then fewer uncommon readings (REQ-47); then folded name and
key. The reading count comes after everything R-09 names as "other conditions" (same level, same name length),
right before the final name and key tie-break. R-09's own vector would pass without that comparison, since its
names fall in the same order; `tests/common_reading.rs` adds 行 and 颃 for `hang`, where they do not. The key is total, so the same input, catalog and history give
the same order (R-03).

**Learning.** Only a successful open is recorded (REQ-57). Clearing history empties recents and all counts
(REQ-58).

**Search runs synchronously on the UI thread** over the current snapshot. Each text change computes and
replaces the results before the next message is read, so stale results are never shown (REQ-53, PERF-08).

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
monitor it is on, in every mode; the remember-position mode uses the last drop. Before any drop, that mode centres
the window in the primary monitor's work area as it is at that summon (the code owner's answer of 2026-12-03),
and writes nothing: the first drag release writes the first remembered position. Writing nothing before the
first drag is the lead's ruling on the third review, confirmed by the code owner on 2026-12-04. WIN-07 applies to a remembered position that is no longer fully visible: the window is
centred on the primary monitor and that position replaces the remembered one.

**Bound to entries.** An item menu, and every action that comes back later, is bound to the entry's key and
never to a row number: the menu shown is remembered with its entry, a choice counts only when it was offered
for that entry in that menu, and it does nothing once the entry is gone. The alias prompt's answer and the
in-process commands name the entry by key too; a command about an entry that is not there does nothing. A
launch belongs to the entry that was opened, not to its path: removing a user item tells its unfinished
launches that they record nothing, so an outcome that arrives after the item was removed, even after the
same path was added back, gives the new entry no recent, no total and no learning.

**Monitors.** A monitor change while the window is shown places it again: on the monitor that holds most of
it, sized for that monitor and moved inside its work area; placed afresh by the summon mode when no monitor
holds any of it. A summon from a second instance while shown uses that placement.

**Nothing half-changed.** Placement, menu items and launch requests are computed before anything in the session
changes.

**Local apps off (the fifth entry, answered on 2026-12-04).** While "search local apps" is off, pinned and
recent entries that come from the REQ-20 sources (Start menus, desktops, packaged apps) are not shown in the
pinned and recent areas. Their records are kept: the pinned and recent lists are not changed, so turning the
setting on again shows them where they were, in the same order. The display limits (REQ-60) apply after the
hiding, to what is shown. That order is the implementer's choice: with a limit of 10, up to 10 user items are
shown even when system entries came first in the list.

**Protocol entries (the tenth entry, answered on 2026-12-04).** An entry whose target is a protocol address has
no "open location" in its item menu. The rest of its menu works: pin or unpin, aliases, removal from the recent
area, and the launch itself.

**Start directories.** A shortcut is handed to the shell as the shortcut file, so its own arguments and start
directory apply (REQ-73). A user-added executable starts in its own folder (O-11); as the code owner answered
on 2026-12-03, `.com`, `.bat` and `.cmd` count as executables, like `.exe` (extension compared without case).
Any other user-added file or folder gets no start directory from the launcher; the system decides.

**Entry points for user items, aliases and history (implementer-chosen means).** The spec states what the user
can do (REQ-30 to REQ-34, REQ-58) but not where; drag and drop is not used, because the window hides when the
user clicks another window. The session offers:

- A window menu: opened by a right-click on the window outside the input box and outside a result row, and by
  Ctrl+M. Items: 添加文件… (system file dialog, owned by the launcher window), 添加文件夹… (system folder
  dialog), 清空使用历史.
- The item menu of a row (right-click on the row, or the Apps key or Shift+F10 on the highlighted row): 打开所在位置
  (not for a protocol entry), 以管理员身份运行 (executable targets only), 固定 or 取消固定, 添加别名…, one 移除别名「…」 per alias, 从最近区移除 in the recent area, and 移除条目 on
  user items only.
- 添加别名… opens a small prompt owned by the launcher window with one input line; Enter confirms, Esc cancels.
- The window does not hide while its own menu, dialog or prompt is open, and still hides on a click in another
  application (S-05). Nothing here adds a result row that is not a matching entry (REQ-40), and nothing reads a
  path typed into the search box as a command.

The same in-process commands (add or remove a user item, set, add or remove an alias, clear history, pin,
unpin, move a pin, remove a recent) are the interface a later settings module calls.

Launch outcomes carry the query that was typed, so learning records the right pair. Opening from the pinned or
recent area records the open but teaches no query. A launch that fails emits a notice and records nothing
(REQ-74); the Windows side shows it. A declined elevation prompt records nothing and shows nothing (REQ-75).
"Open location" is not an open of the entry and records nothing.

**Rule of the Windows crate: no borrow across a re-entrant call.** The Windows side applies effects without
holding any borrow of the session or the app state across a call that can re-enter the window procedure:
`ShowWindow`, `SetForegroundWindow`, `SetFocus`, `UpdateWindow`, `SetWindowPos`, `DestroyWindow`,
`TrackPopupMenu`, `SendMessage` and anything else that sends messages synchronously. It copies what it needs out
of the state, releases the borrow, then calls. The app state is reached only through `try_borrow_mut`; an
event that arrives while it is borrowed is logged and dropped (a window message gets default processing)
instead of panicking.

## 5. Windows side

**Threads.**

| Thread | Owns | Talks by |
| --- | --- | --- |
| UI (STA) | window, input box, hotkey, render target, `Session` | window messages; search runs here |
| Indexer | `CatalogBuilder`, directory change watches, scan and retry times | waits on the watches and a wake event; makes no file-system call of its own; posts a new snapshot to the UI thread |
| Scan workers (STA, one per running scan) | one source scan, including its known-folder lookup and the watch it creates | send the outcome to the indexer's mailbox; at most one per source; one that misses its deadline is left to finish and its source is not scanned again until it returns |
| Check worker (one at a time) | the existence checks of user items | sends the results to the indexer's mailbox |
| Launch (STA, one per launch) | nothing lasting | queues the launch outcome in a mailbox and posts a message; the UI thread drains the mailbox on every message, so an outcome whose message could not be posted still arrives |
| Icon (STA) | icon pixel cache | posts pixels to the UI thread |
| Writer | the newest unsaved snapshot of each file | writes a temp file, then renames it over the old one; retries |
| Log | a bounded queue of lines (1,000; past that the oldest are dropped and the log says how many) | the UI thread only appends; the log file starts afresh past 1 MB while running, keeping the full one as `.1` |
| Settings watch | a change watch on the data folder | hands a changed, parsable settings file to the settings link |

If the indexer cannot create its wake event, it logs it and publishes every enabled source as failed. When
waiting on its handles fails, it drops its watches and waits on the wake event alone for 1 second, doubling
up to 60 seconds, rescanning the sources it can no longer watch; no loop spins on a failed wait. Dropping the
indexer stops its thread and waits for it.

A panic is contained at the job that raised it, logged, and the thread goes on to its next job; a guard at a
thread's entry alone would let one panic end the thread for good. The jobs are: on the indexer, each message
it handles, each catalog build (a build that panics sends nothing, so the last good catalog stays, and the
next scan builds again) and each scan start, with a guard around each turn as well that pauses on the wake
event alone (1 second, doubling up to 60) so a panic that repeats cannot spin it; on the scan and check
workers, the scan or the checks; on the icon thread, each request; on a launch thread, its launch (a panic is
a failed launch, so the session retires it); on the writer, each file write (a panic is a failed write, kept
and tried again); on the log thread, each batch of lines; on the settings watch, each change; on the UI
thread, each window message. A panic therefore costs that one action, not the thread or the process. Every profile keeps the default unwinding panic strategy.

**Window and input.** One top-level popup with the tool-window and topmost styles, created hidden at start and
reused, so it has no taskbar button and no Alt+Tab entry (REQ-09). The input box is the system edit control,
so caret, selection, clipboard and every input method behave as in any edit box. Enter and Esc are taken
from the message loop before translation; during input-method composition the system delivers them as the
process key, so they reach the input method, not the launcher (REQ-54).

**Memory.** The executable embeds a manifest (`src/finaltools.manifest`, linked in by `build.rs`) asking for the
segment heap. The default heap keeps memory that the launcher has freed committed, so the hidden launcher's
private bytes followed the most it had ever held; the segment heap gives freed memory back to the system.
Nothing is released when the window hides and no timer runs for memory. Test builds carry a memory probe
(`memprobe.rs`): on `WM_MEMPROBE` it writes where its private bytes are (each heap, thread stacks, other
private allocations, charged image pages, threads and modules), for the measurement harness.

**Start.** Open the data folder, then the single-instance check, then the window, then settings, user data,
monitors and the hotkey; the known-folder lookups run later on the scan workers, so nothing slow sits before
the hotkey is registered (PERF-04). The window is created without its name and named only after the hotkey is
registered: the name is how a second start (or anything else) finds it, so whoever can find it can summon it. The single-instance name is derived from the canonical data folder (links,
`.` and `..` resolved, spelling as stored, compared without case), so every spelling of one folder gives one
instance. A second start finds the first window and asks it to summon (REQ-07), waiting up to 10 seconds for
it to appear. A second start that cannot hand over shows the reason in a message box and exits with code 4,
never 0. A setup step that fails releases what the earlier steps created.

**Summon.** On the hotkey message: remember the foreground window, read the pointer position that belongs to
the hotkey message and its monitor, place, show, take the foreground, focus the input, paint synchronously.
When the monitors cannot be listed, the system's primary work area is used; when that cannot be read either,
it is logged and the window is not shown. Toggle and Esc on empty input give the
foreground back to the remembered window and hide (REQ-02, REQ-04). Deactivation hides (REQ-03), except while
the launcher's own menu, dialog or prompt is open. When the hotkey cannot be registered (it is taken by another
program), a small notice window says so for 8 seconds without taking the focus, and the program keeps running.

**Launch.** On Enter the window hides first, after allowing any process to take the foreground, and the launch
thread then calls the shell. Shortcuts are handed to the shell as the shortcut file, so its own arguments and
start directory apply (REQ-73); an executable path gets its own folder as start directory. Packaged apps start
through the application activation manager. "Open location" opens the parent folder with the target
selected. Spike 1 compared this order with keeping the window cloaked until the shell call returns; both bring
the launched window to the front every time, and hide-first is kept (section 8). A missing file, or a shortcut
whose target is missing, is reported before the shell is called; the shell runs without its own error UI, and
its failure becomes the launcher's notice (REQ-74); a declined elevation prompt is a cancel (REQ-75).

**Drawing.** Direct2D with a software render target and DirectWrite, colour fonts on. Layout and hit testing
come from one core function, so what is drawn and what is clickable agree. Single column. Width 640 DIP or
the work-area width when smaller (WIN-06); height follows content up to the rows that fit. The render target
is kept while hidden: releasing it gave back no measurable private memory (section 8). Font "Microsoft YaHei
UI"; highlighted characters in bold and the mark colour. Colours follow the system: high contrast colours when
high contrast is on, otherwise the app light or dark mode. Icons come from an icon thread through the shell
item image factory; a row shows a placeholder until its icon arrives, and a missing icon stays a placeholder.
The icon cache holds only keys of the current catalog and user items and is pruned when the catalog is
replaced; an icon that failed is asked for again after a replacement. When resizing the render target fails,
the target is dropped and made again.

**Sources.** Start-menu folders of the current user and all users, recursively; the user and public desktop,
top level only. Shortcut target, arguments and start directory through the shell link object, every getter's
result checked and the buffers sized from the documented limits (32,767 characters plus the terminator); a
value that fills its buffer with no terminator is not taken. Display name through the shell item, which
applies localized names (REQ-23). A shortcut whose data could not be read is an unreadable file (section 2).
A failed known-folder lookup is a failed source, tried again on the retry schedule, never a source turned off.
An error while listing the packaged apps, or reading one's name, fails that scan. Internet shortcuts: `http` and `https` links
are dropped, app-protocol links are kept when the scheme has a registered handler (REQ-21). Packaged apps:
the shell applications folder, an item counting as packaged when its `System.AppUserModel.PackageFamilyName`
property is present (resolved by name at run time, since the `windows` crate has no constant for it).

**Refresh (REQ-26, PERF-05).** The guarantee: while the window is shown, an entry added, changed or removed in
a source is searchable as such within 10 seconds of the later of the change and the summon. Measured from the
change (or the summon) to the entry being searchable in the shown window.

How it is met. A directory change notification per shortcut folder (recursive for the Start menu folders, top
level for the desktops), created by the scan worker before it reads the folder, so a change during the scan is
not missed. Packaged apps have no proven signal, so they count as unwatched; a change notification on the
per-user packages folder (`%LOCALAPPDATA%\Packages`, a folder appears there when a packaged app is registered)
is only a hint that rescans sooner. A signal makes the source due 750 ms after the last change of a burst, but
never later than 2 seconds after its first change, so a stream of changes cannot postpone the scan. Scans are
given up after 5 seconds (REQ-27); the slowest scan measured on the test machine took 4.24 seconds (section 8),
and the 5 seconds are taken as the worst scan time. An unwatched source is rescanned at summon when its last
scan started more than 5 seconds ago (the bound minus the worst scan time), and while the window is shown
whenever its last scan start reaches 5 seconds. Each source's result is published as soon as its scan
finishes. So a watched source is scanned at most 2 seconds after a change, or right after a scan running at
the time of the change returns (at most 5 seconds), and that scan finishes within 5 more; an unwatched source's
next scan starts within 5 seconds of the change or the summon and finishes within 5 more. A scan that misses
its deadline leaves the source failed, and the guarantee is not met for that source until a later scan
succeeds. No periodic timer while hidden.

A watch whose folder goes away is dropped and its source rescanned, and watched again once it reads. At most
one scan worker runs per source; one that times out is left to finish, its last good items stay, and the
source is not scanned again until the worker returns. A failed source retries at 5, 10 and 20 seconds and then
every 60 seconds, only while it is failed. No catalog cache on disk: the empty view says entries are still
loading until every source has been scanned once (REQ-28). On each summon the indexer also has the check
worker test that user items still exist; a missing one is shown as broken. A check that hangs on a slow or
disconnected drive holds up neither the indexer nor the scans.

**Elevation.** "Run as administrator" is offered for an entry whose launch target is an executable file: a
shortcut to one, or a user-added one. Executable means `.exe`, `.com`, `.bat` or `.cmd`, extension compared
without case (the code owner's answer of 2026-12-03 for the last three). Not for packaged apps, protocol
entries, documents or folders.

**Do-not-disturb (WIN-10).** The module asks a `SummonGate` before summoning. The gate is a field of the app's
`Options`, "allow" by default, and 04-preferences supplies the setting.

**Settings without a restart (REQ-60).** `SettingsLink::apply` is a thread-safe entry point that a later
settings module calls in process; it keeps the newest settings and posts a message, and the UI thread applies
them (a new hotkey is registered, the old one released). The module also watches its own settings file in the
data folder: a change that parses is applied the same way; one that does not parse is logged and the file left
as it is.

## 6. Tests

- **Core.** One test per vector id whose expectation the core can decide, named by the id, in
  `tests/vectors.rs`. It reads `specs/01-launcher.md` with `include_str!` and parses the CAT-A block, the M and H
  tables and LAYOUT-1, failing if it finds fewer rows than the spec has. Every query is typed into the session
  one character at a time, and after every character the view must be results for exactly that text. One test
  runs every vector in a row. `tests/prefixes.rs` takes every prefix of every M, H, R
  and L query at two levels: the search over a set holding only the must-contain entry finds it; and the session, typed key by key, is never left with rows of an earlier text and meets the vector at the
  full query; prefixes that are not a stated form are listed in the test and must find nothing.
  `tests/forms.rs` holds the forms table; `tests/answers.rs` pins the answers about the forms and the levels
  (the second, third, sixth, thirteenth and fourteenth entries); `tests/session_rules.rs` the rules of sections 2
  and 4, among them the fifth, seventh, ninth, tenth and eleventh entries. `tests/cost.rs` counts the matcher's
  steps (the bounds of section 3) and `tests/no_rebuild.rs`, alone in its binary with a counting allocator,
  checks that a miss allocates nothing.
  Spec final v2: `tests/vectors.rs` also reads CAT-C and the three tables of 4.12 from the spec text and has
  one test per X vector, and runs N-01 to N-06 step by step (N-04 carries the stored state across a restart
  with the primary monitor changed in between; N-06 holds all K launches outstanding at once, with its control
  run). Every id of 4.12 and 4.13 has a test, which two tests check against the spec text.
- **Headless Windows** (`crates/ft-launcher-win/tests/headless.rs`). Real folder scans over temporary trees with
  shortcut and internet-shortcut files created at test time (SRC-01 to SRC-14), the packaged Calculator's name
  and icon (SRC-13), a missing icon, an unreadable folder, shortcut arguments and start directory, launch
  failures, setting aside an unparsable stored file, N-02 and N-03 on real shortcut files, and the indexer: a new and a removed shortcut seen within
  the bound (U-01, U-02), a folder that cannot be read (U-04), and a failed rescan keeping the old items.
  `crates/ft-launcher-win/tests/failures.rs` drives the indexer through a fake scanner (hung scans, slow
  existence checks, bursts of changes, an unwatched source while shown) and the storage, log, icon cache,
  single-instance name, monitor fallback and launch mailbox through their failure paths.
- **Desktop** (`tests/desktop.rs`, feature `desktop-tests`, run one at a time). The real binary with injected
  input. Always a temporary data folder, injected source folders (`--start-menu-user` and the like, packaged
  apps off unless the test needs them), the hotkey Ctrl+Alt+Shift+F9, and the foreground window and pointer put
  back. The launcher under test writes its visible state (window rectangle, text, rows, highlight, menu,
  notice) to a file the test names, and the test waits on that file; `src/bin/ft-probe.rs` stands in for the
  text editor and for launched programs, recording its start directory and arguments. The probe that stands in for a text editor
  has no input method attached; the launcher under test takes a test-only switch that detaches the input method
  from its input box for the tests that type letters, and S-11 runs without it. The input method active on the
  development machine turns injected letters into composition otherwise. The switch exists only under a cargo
  feature that the release binary does not enable, and the phase 4 measurements are taken on a build without
  it. Typing tests assert the final query.
  Desktop tests touch only what they created. Before every injected key the foreground window, and before
  every click or drag the window under the point, must belong to a process the test started (its launchers,
  the editor probe, or a probe copy in one of its temporary folders); otherwise the test fails and injects
  nothing more. Every process a test starts is killed by a guard on every way out. File manager windows are
  listed through the shell before a test, and only new ones whose folder is the test's own folder, matched by
  full path, are closed. Shown and hidden are read from the real window; the state file is used only for what
  the window holds, and a state that cannot be read fails the test.

  **A person at the same desk.** The tests share the keyboard, the pointer and the foreground with whoever uses
  the machine, and a person's input cannot be told apart from the test's by the launcher. So the kit watches
  the desk from its own thread (a foreground-change hook and low-level keyboard and mouse hooks, which only
  observe) and keeps a timeline per test: every foreground change, every key and button event marked injected
  or physical, and its own steps. Before it injects anything it waits until nobody has used the keyboard or
  mouse for 1.5 s and no key or button is held, for at most five minutes; a click is one input batch that moves
  the pointer to the exact pixel and presses there, so a person's pointer move cannot come between the two
  (`the_kits_clicks_land_on_the_exact_pixel` checks the pixel). Every failure message says whether a person's
  input arrived during the test and carries the timeline. Which physical key was pressed is never recorded,
  titles of windows the test does not drive are not printed, and the launcher's text is withheld from a
  failure message when a person typed during the test. In test builds the launcher also logs what each hotkey
  found, what showing and hiding achieved and where an activation went; the measured release build does not.
- **Needs a person.** The consent prompt (O-06, O-07), unplugging a monitor (D-07), changing scale (D-09),
  moving the taskbar (D-10), installing a packaged app (U-03, which also needs developer mode). They are not
  automated; the phase report gives the steps for each, and their decision logic is covered by core tests.
  D-02 to D-05 and D-11 need more than one monitor; this machine has one, so they are reported as not run.
  So does N-04's desktop part (LAYOUT-1 and a change of primary monitor between runs); its core test runs.

## 7. Declared values

Declared before any measurement. A change needs a measurement that forces it.

| Item | Value |
| --- | --- |
| Default hotkey | `Alt+Space` |
| Learning count for R-04 | 2 successful opens of the same entry with the same folded query |
| PERF-05 refresh bound | 10 seconds for every source, from the later of the change and the summon to the entry searchable in the shown window |
| Refresh timing | quiet period 750 ms, burst cap 2 s, scan deadline and worst scan time 5 s, rescan of unwatched sources at summon and while shown after 5 s |
| PERF-06 ceiling | average at most 0.1 % of one logical processor |
| PERF-06 window | 600 seconds with the window hidden and no input, starting 60 seconds after the last hide |
| PERF-06 metric | process kernel plus user time from `GetProcessTimes`, divided by wall time |
| PERF-07 metric | `PrivateUsage` from `GetProcessMemoryInfo` is the pass or fail figure; working set is reported beside it |
| Window width W | 640 DIP |
| Input retention default | 30 seconds |
| Pinned and recent display limits | 10 and 10 |
| Layout | single column, so K-07 to K-10 do not apply |
| P-10 | A08 reappears in the recent area after it is unpinned |
| Window menu | right-click outside the input box and the rows, or Ctrl+M |
| Item menu | right-click on a row, or the Apps key or Shift+F10 on the highlighted row |
| Empty result text | 没有匹配的条目 |
| Empty input text, nothing pinned or recent | 输入名称、拼音或首字母来搜索 |
| Still loading (REQ-28) | （部分条目仍在加载） |
| Alias row second line | 别名：followed by the alias |
| Broken user item mark (REQ-32) | （已失效） |
| Alias prompt title | 添加别名 |
| Notice display time | 8 seconds |
| Character classes after folding (the lead's ruling on the third review, confirmed by the code owner on 2026-12-04) | English letters A to Z, digits 0 to 9; initials and readings pass over Unicode punctuation, white space and symbols and stop at anything else; literal matching unchanged, so `ct` does not find Café Tools while `caf` does (section 3) |
| Remember-position mode before any drag (the lead's ruling on the third review, confirmed by the code owner on 2026-12-04) | centred on the primary work area at each summon, nothing written until the first drag (section 4) |
| A late launch of a removed user item (the lead's ruling on the third review, confirmed by the code owner on 2026-12-04) | teaches nothing to the same path added back (section 4) |

## 8. Spike results

The spikes were throw-away programs; what they proved became the desktop tests and their helpers
(`tests/desktop/kit.rs`, `src/bin/ft-probe.rs`), and the spike files are deleted.

Machine: Intel Core i7-12700K (20 logical processors), 31.8 GB, NVIDIA GeForce RTX 5070 Ti and Intel UHD 770,
Windows 11 Pro 10.0.26200, one monitor 2560 x 1440 at 150 % (work area 2560 x 1368), en-US display language,
Chinese (Simplified) input method active. Release builds; hotkey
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
The phase 4 measurement of the shipped launcher, after the whole PERF-01 to PERF-08 sequence on the benchmark
set and this machine's real sources, first found 37.9 MB private while hidden: over the 30 MB limit. The
default heap kept up to 21 MB of freed memory committed, and no call at hide gave it back. The launcher
therefore runs on the segment heap (see "Memory" in section 5), which brought the same run to 23.1 MB. The
software target's rasterizer keeps a block of about 6 MB once a long list has been drawn, whatever is
released; that is part of the 23.1 MB. The phase 4 report, section 2a, has the step-by-step table.

**Spike 3: packaged apps.** The applications folder lists 175 items, 49 with a package family name; every
item whose id has the form `family!app` is among them. Calculator is found by its application id
`Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`, shown as "Calculator" (this machine's display language), with
a real icon (768 opaque pixels, 355 colours at 32 px). A full enumeration with names, ids and the package flag
takes 372 ms the first time and 207 ms p50 (214 ms max) after that. The package catalog opens for the current
user and all four of its events register; the shell change notification on the applications folder
registers. Neither was tested against a real package change: developer mode is off, and installing or
re-registering a package would change the operator's installed apps. The summon-time rescan of a stale source
(about 0.2 s, off the UI thread) carries PERF-05 for packaged apps until a signal is proven.

**Spike 4: scan times.** Each real source scanned 31 times by a release build on the test machine, one source
at a time, to set the worst scan time that the refresh guarantee rests on.

| Source | Items | p50 | p95 | Max |
| --- | --- | --- | --- | --- |
| Start menu, current user | 56 | 205 ms | 299 ms | 435 ms |
| Start menu, all users | 80 | 139 ms | 351 ms | 1,474 ms |
| Desktop, current user | 29 | 59 ms | 82 ms | 240 ms |
| Desktop, public | 14 | 21 ms | 41 ms | 298 ms |
| Packaged apps | 49 | 230 ms | 441 ms | 4,237 ms |

The slowest scan took 4.24 seconds, so the 5-second scan deadline is taken as the worst scan time, and
unwatched sources are rescanned once their last scan is 10 - 5 = 5 seconds old.

**Spike 5: the first key after the hotkey (S-01).** The chord sent as a person presses it, then `abc` as
Unicode characters 0, 5, 10 and 20 ms after the last key of the chord is released, 50 tries each, the editor
probe in front before each try, on the debug build the desktop tests run: all 200 tries put `abc` in the launcher and nothing in the editor. S-01 sends
the first character 0 ms after the release.
