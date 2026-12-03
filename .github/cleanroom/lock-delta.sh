#!/usr/bin/env bash
# cleanroom-ai Rust pack: Cargo.lock delta.
#
# Usage: lock-delta.sh <base> <head>
#
# Prints, as Markdown, the crates added, removed and changed in
# <cargo root>/Cargo.lock between the merge base and the head, for the
# reviewer. It judges nothing. Reads git objects only.
# <cargo root> is $CLEANROOM_CARGO_ROOT, default "." (the repository root).
#
# What it reads, in each of the two commits:
#   - The path is looked up with git ls-tree. No entry at that path means "no
#     lockfile" and counts as an empty list of crates.
#   - An entry that is not a regular file (a directory, a symlink, a
#     submodule) is an error.
#   - The blob is read with git cat-file. Any git failure is an error.
#   - The content must be UTF-8 text without NUL bytes, or it is an error.
#   - In each [[package]] table it reads the lines whose first word is name,
#     version or source (the word followed by anything but a letter, digit,
#     _ or -). Each must have the form  key = "value"  (as cargo writes it),
#     each may appear once, and name and version are required. Anything else
#     about these three keys is an error, such as a source line without "=".
# Everything else in the file (checksums, dependency lists, other tables,
# comments) is not read and not checked as TOML. A crate is "changed" when
# its set of (version, source) pairs differs between the two commits.
#
# Exit status: 0 the table was printed, 2 an error above or a git error
# (the job then fails). Errors go to standard error.
set -euo pipefail
export LC_ALL=C

die() { printf 'lock-delta: %s\n' "$*" >&2; exit 2; }

[ "$#" -eq 2 ] || die "usage: lock-delta.sh <base> <head>"
command -v iconv >/dev/null || die "iconv is required"
cd "$(git rev-parse --show-toplevel)"
base_sha=$(git rev-parse --verify --quiet "${1}^{commit}") || die "cannot resolve base"
head_sha=$(git rev-parse --verify --quiet "${2}^{commit}") || die "cannot resolve head"
mb=$(git merge-base "$base_sha" "$head_sha") || die "no merge base"

root=${CLEANROOM_CARGO_ROOT:-.}
root=${root#./}
root=${root%/}
if [ -z "$root" ] || [ "$root" = . ]; then lock=Cargo.lock; else lock="$root/Cargo.lock"; fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# One "name<TAB>version<TAB>source" line per [[package]] entry of the lockfile
# in commit $1, sorted, written to $2.
packages() {
  local commit=$1 out=$2 entry="$work/entry" blob="$work/blob" rec meta
  git ls-tree -z --full-tree "$commit" -- "$lock" >"$entry" || die "git ls-tree failed on $lock at ${commit:0:12}"
  if [ ! -s "$entry" ]; then
    : >"$out"
    return 0
  fi
  IFS= read -r -d '' rec <"$entry" || die "cannot parse git ls-tree output for $lock"
  meta=${rec%%$'\t'*}
  [ "${rec#*$'\t'}" = "$lock" ] || die "git ls-tree returned another path for $lock"
  [[ $meta =~ ^(100644|100755)\ blob\ ([0-9a-f]{40}|[0-9a-f]{64})$ ]] ||
    die "$lock at ${commit:0:12} is not a regular file ($meta)"
  git cat-file blob "${BASH_REMATCH[2]}" >"$blob" || die "cannot read $lock at ${commit:0:12}"
  if [ "$(tr -cd '\000' <"$blob" | wc -c)" -ne 0 ] || ! iconv -f UTF-8 -t UTF-8 <"$blob" >/dev/null 2>&1; then
    die "$lock at ${commit:0:12} is not UTF-8 text"
  fi
  # shellcheck disable=SC2016 # awk program
  awk '
    function fail(n, msg) { printf "line %d: %s\n", n, msg > "/dev/stderr"; bad = 1; exit 3 }
    function emit() {
      if (inpkg) {
        if (!("name" in got) || !("version" in got)) fail(start, "[[package]] entry without a name or version line")
        printf "%s\t%s\t%s\n", got["name"], got["version"], ("source" in got) ? got["source"] : ""
      }
      inpkg = 0; delete got
    }
    { sub(/\r$/, "") }
    /^\[\[package\]\][ \t]*$/ { emit(); inpkg = 1; start = FNR; next }
    /^[ \t]*\[/ { emit(); next }
    inpkg && /^[ \t]*(name|version|source)([^A-Za-z0-9_-]|$)/ {
      if (!match($0, /^(name|version|source) = "[^"\\]*"$/)) fail(FNR, "unexpected form of a name, version or source line")
      key = $0; sub(/ = .*/, "", key)
      if (key in got) fail(FNR, "second " key " line in one [[package]] entry")
      val = $0; sub(/^[a-z]+ = "/, "", val); sub(/"$/, "", val)
      got[key] = val
    }
    END { if (!bad) emit() }' "$blob" >"$out.raw" 2>"$work/err" ||
    die "cannot read $lock at ${commit:0:12}: $(head -n 1 "$work/err")"
  sort -u "$out.raw" >"$out" || die "sort failed"
}

packages "$mb" "$work/old"
packages "$head_sha" "$work/new"

md() { local s=$1; s=${s//|/\\|}; s=${s//</&lt;}; printf '%s' "$s"; }

printf '### Cargo.lock changes\n\n'
# shellcheck disable=SC2016 # literal backticks for Markdown
printf '`%s`, merge base `%.12s` to head `%.12s`. Only crate names, versions and sources are compared.\n\n' "$(md "$lock")" "$mb" "$head_sha"

if cmp -s "$work/old" "$work/new"; then
  printf 'No crate added, removed or changed.\n'
  exit 0
fi

cut -f1 "$work/old" | sort -u >"$work/old-names"
cut -f1 "$work/new" | sort -u >"$work/new-names"

printf '| change | crate | before | after | source after |\n|---|---|---|---|---|\n'
row() {
  local change=$1 name=$2 before after src
  before=$(awk -F '\t' -v n="$name" '$1 == n { printf "%s%s", sep, $2; sep = ", " }' "$work/old")
  after=$(awk -F '\t' -v n="$name" '$1 == n { printf "%s%s", sep, $2; sep = ", " }' "$work/new")
  src=$(awk -F '\t' -v n="$name" '$1 == n && $3 != "" { printf "%s%s", sep, $3; sep = ", " }' "$work/new")
  [ -n "$src" ] || src="-"
  printf '| %s | %s | %s | %s | %s |\n' "$change" "$(md "$name")" "$(md "${before:--}")" "$(md "${after:--}")" "$(md "$src")"
}
comm -13 "$work/old-names" "$work/new-names" | while IFS= read -r n; do row added "$n"; done
comm -23 "$work/old-names" "$work/new-names" | while IFS= read -r n; do row removed "$n"; done
comm -12 "$work/old-names" "$work/new-names" | while IFS= read -r n; do
  if ! cmp -s <(awk -F '\t' -v n="$n" '$1 == n' "$work/old") <(awk -F '\t' -v n="$n" '$1 == n' "$work/new"); then
    row changed "$n"
  fi
done
