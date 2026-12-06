# Spec gaps

Questions the implementation could not answer from `specs/`. The gap gate reads this file.

Each entry is a level-2 heading with the gap id, then a `Status:` line (`open` or `resolved`), then a
one-line `Question:`. A resolved entry also has one `Spec:` line naming the requirement in `specs/` that
answers it. Nothing else goes in an entry; blank lines between its lines are fine:

    ## GAP-<nn>
    Status: resolved
    Question: <one question>
    Spec: <requirement id>

An agent appends only a new entry with `Status: open` and the `Question:` line, nothing about how an
original implementation does it, and puts the matching marker in the code. A human answers by amending
`specs/` and marking the entry resolved; the marker comes out of the code in the pull request that
implements the answer. Protected CI rejects any open entry, any marker outside `specs/`, and any text
from the first entry heading on that is not an entry, so `main` never holds an open gap. Free text such
as this belongs above the first entry and names no gap id.

Entries start below.

## GAP-01
Status: resolved
Question: Under REQ-47, which reading of a multi-reading Han character is the common reading inside a word that no vector in section 4 fixes?
Spec: REQ-84

## GAP-02
Status: resolved
Question: Under REQ-44 and REQ-45, which ASCII spelling in Q, if any, stands for ü in a reading?
Spec: REQ-85

## GAP-03
Status: resolved
Question: Under REQ-43, does a change from a lower-case to an upper-case letter, or between a letter and a digit, inside one run of letters start a new English word?
Spec: REQ-81

## GAP-04
Status: resolved
Question: Under REQ-43 to REQ-46, may a match through word initials or readings start at an English word or Han character other than the first one in N?
Spec: REQ-82

## GAP-05
Status: resolved
Question: Under REQ-29 and REQ-61, are pinned and recent entries that come from REQ-20 sources shown in the pinned and recent areas while "search local apps" is off?
Spec: REQ-87

## GAP-06
Status: resolved
Question: Under REQ-55, which tier applies when Q equals the whole of N only after removing the spaces inside N, or only through readings?
Spec: REQ-86

## GAP-07
Status: resolved
Question: Under REQ-24 and REQ-73, when two shortcuts have the same display name and the same target but different arguments or start directories, whose arguments and start directory does the single entry use?
Spec: REQ-79

## GAP-08
Status: resolved
Question: Under REQ-71, does an entry whose target is a .com, .bat or .cmd file count as an executable entry that offers run as administrator?
Spec: REQ-88

## GAP-09
Status: resolved
Question: Under REQ-10 option ④ and WIN-07, where does the window appear when no position has been remembered yet because the user has never dragged it?
Spec: REQ-78

## GAP-10
Status: resolved
Question: Under REQ-76, what does "open location" open for an entry whose target is a protocol address and not a file?
Spec: REQ-76

## GAP-11
Status: resolved
Question: Under REQ-31, do the aliases and usage history of a removed user item apply again when the same path is added back?
Spec: REQ-80

## GAP-12
Status: resolved
Question: Under REQ-73, is a .com, .bat or .cmd user item an executable file whose start directory is its own folder?
Spec: REQ-73

## GAP-13
Status: resolved
Question: Under REQ-43 and REQ-46, does a run of digits in N count as English text, that is, a word whose initial is its first digit and text that Q gives as written?
Spec: REQ-81

## GAP-14
Status: resolved
Question: Under REQ-43 to REQ-45, may a match through word initials or readings pass over other text between the words or Han characters it uses (Han text between English words, or text other than white space between Han characters)?
Spec: REQ-83

## GAP-15
Status: resolved
Question: Under REQ-46 and REQ-83, may a punctuation mark or symbol of N between two units of the mixed form also be given in Q as written, or is it only passed over?
Spec: REQ-89

## GAP-16
Status: resolved
Question: Under REQ-46, must the characters of N after its last English word, digit run or Han character be given in Q for the mixed form to match, or may they be left out of Q?
Spec: REQ-90

## GAP-17
Status: resolved
Question: Under REQ-41 and REQ-81, does a character that case-insensitive comparison relates to a letter a to z without being one, such as the Kelvin sign or the long s, count as an English letter?
Spec: REQ-91

## GAP-18
Status: resolved
Question: Under REQ-217, does clipboard content that offers an image only in a registered format such as PNG, with no standard bitmap format, count as containing a bitmap image?
Spec: REQ-217

## GAP-19
Status: resolved
Question: Under REQ-221 and REQ-223, is the fourth byte of each pixel of a 32-bit bitmap whose header declares no alpha channel transparency, or padding that is ignored?
Spec: REQ-221

## GAP-20
Status: resolved
Question: Under PERF-208, what size is the launcher's catalog while the shared 30 MB budget is measured?
Spec: PERF-208

## GAP-21
Status: resolved
Question: Under REQ-233 and REQ-234, does an entry that has expired come back when the system clock is set back before its content has been deleted?
Spec: REQ-234

## GAP-22
Status: resolved
Question: Under REQ-216, what type does a path get when it exists but it cannot be told within the time limit whether it is a file or a folder?
Spec: REQ-216

## GAP-23
Status: resolved
Question: Under REQ-262 and REQ-267, what are the name and the search name of a path with no last segment, such as a drive root or a share root?
Spec: REQ-262

## GAP-24
Status: resolved
Question: Under REQ-220, REQ-260 and REQ-267, how is an unpaired UTF-16 surrogate in a text entry shown and searched?
Spec: REQ-220

## GAP-25
Status: resolved
Question: Under REQ-223, are two paths that differ only in letter case the same path when neither of them exists any more?
Spec: REQ-223

## GAP-26
Status: resolved
Question: Under REQ-237, in what order are entries removed when one settings change lowers several limits at once?
Spec: REQ-237

## GAP-27
Status: resolved
Question: Under REQ-286, what happens when a use has already emptied the system clipboard and writing the entry to it then fails?
Spec: REQ-286

## GAP-28
Status: resolved
Question: Under REQ-217 and REQ-240, is a standard bitmap whose width or height is 0 recorded as an image entry?
Spec: REQ-217

## GAP-29
Status: resolved
Question: Under REQ-221, does a 32-bit bitmap whose header carries a non-zero alpha mask declare an alpha channel when its compression is BI_RGB rather than BI_BITFIELDS?
Spec: REQ-221

## GAP-30
Status: resolved
Question: Under REQ-243 and REQ-247, what happens when the saved content of a text entry is found unreadable only after startup, when the user previews or uses the entry?
Spec: REQ-243

## GAP-31
Status: resolved
Question: Under REQ-260 and REQ-267, which characters count as line breaks when the summary of a text entry is shown, and does that change what a search matches?
Spec: REQ-260

## GAP-32
Status: resolved
Question: Under REQ-298 and REQ-247, does history data that could not be read at startup and was left on disk count toward the disk usage reading?
Spec: REQ-298

## GAP-33
Status: resolved
Question: Under REQ-287 and REQ-248, which window is the original window when the history window is shown without focus and the user presses the history hotkey again to focus it?
Spec: REQ-287

## GAP-34
Status: resolved
Question: Under REQ-255 and WIN-204, what happens to the input window when a switch from it to the history window is blocked by the full-screen do-not-disturb setting?
Spec: REQ-255
