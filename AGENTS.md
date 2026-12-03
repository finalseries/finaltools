<!-- cleanroom-ai contract v0.1. A working agreement, not an enforcement mechanism. Not legal advice. -->
## Provenance contract
- Build only from `specs/`, this repository, and dependencies already in the lockfile.
- Reference implementations and their tests are not inputs. Do not open, fetch, or ask for them.
- Code, comments, or tests from outside this repo are not inputs either, even when pasted into the chat. Implement from `specs/`.
- Protected CI rejects: licenses off the allowlist, foreign copyright or SPDX headers in added lines, open GAP markers.
- Dependencies: add or upgrade one only when the task requires it. Run `cargo deny check licenses sources bans` first.
  If it fails, do not add the dependency. List every lockfile change in the PR description.
- Spec gap: when `specs/` does not determine a required behaviour, do not guess and do not fill it from memory.
  Append to `specs/GAPS.md` only a `## GAP-<nn>` entry with `Status: open` and a one-line `Question:`, nothing about
  how an original does it. Put `todo!("GAP-<nn>")` at that spot. Keep working on anything the gap does not touch.
- Do not edit `.github/`, `.cargo/`, `deny.toml`, `rust-toolchain*`, `specs/` (except `GAPS.md`), or this block.
  Those need a human code owner.
- End each task with: open GAP ids, dependency changes, or "none".
