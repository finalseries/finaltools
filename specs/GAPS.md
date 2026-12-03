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
Status: open
Question: Under REQ-47, which reading of a multi-reading Han character is the common reading inside a word that no vector in section 4 fixes?

## GAP-02
Status: open
Question: Under REQ-44 and REQ-45, which ASCII spelling in Q, if any, stands for ü in a reading?

## GAP-03
Status: open
Question: Under REQ-43, does a change from a lower-case to an upper-case letter, or between a letter and a digit, inside one run of letters start a new English word?

## GAP-04
Status: open
Question: Under REQ-43 to REQ-46, may a match through word initials or readings start at an English word or Han character other than the first one in N?

## GAP-05
Status: open
Question: Under REQ-29 and REQ-61, are pinned and recent entries that come from REQ-20 sources shown in the pinned and recent areas while "search local apps" is off?

## GAP-06
Status: open
Question: Under REQ-55, which tier applies when Q equals the whole of N only after removing the spaces inside N, or only through readings?

## GAP-07
Status: open
Question: Under REQ-24 and REQ-73, when two shortcuts have the same display name and the same target but different arguments or start directories, whose arguments and start directory does the single entry use?

## GAP-08
Status: open
Question: Under REQ-71, does an entry whose target is a .com, .bat or .cmd file count as an executable entry that offers run as administrator?

## GAP-09
Status: open
Question: Under REQ-10 option ④ and WIN-07, where does the window appear when no position has been remembered yet because the user has never dragged it?

## GAP-10
Status: open
Question: Under REQ-76, what does "open location" open for an entry whose target is a protocol address and not a file?

## GAP-11
Status: open
Question: Under REQ-31, do the aliases and usage history of a removed user item apply again when the same path is added back?

## GAP-12
Status: open
Question: Under REQ-73, is a .com, .bat or .cmd user item an executable file whose start directory is its own folder?

## GAP-13
Status: open
Question: Under REQ-43 and REQ-46, does a run of digits in N count as English text, that is, a word whose initial is its first digit and text that Q gives as written?

## GAP-14
Status: open
Question: Under REQ-43 to REQ-45, may a match through word initials or readings pass over other text between the words or Han characters it uses (Han text between English words, or text other than white space between Han characters)?
