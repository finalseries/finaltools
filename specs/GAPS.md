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
