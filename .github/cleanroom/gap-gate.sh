#!/usr/bin/env bash
# cleanroom-ai gap gate.
#
# Usage: gap-gate.sh <head>
#
# Reads git objects only. Nothing from the pull request is checked out or run.
#
# Marker: GAP- followed by digits, as a whole word, in any tracked file of the
# head tree outside specs/.
#
# specs/GAPS.md, when present, must be a regular file of UTF-8 text. Everything
# before the first line that starts with "## " is free text, except that it may
# not name a gap id (GAP- and digits). From that line on, the file is a list of
# entries and nothing else; blank lines are allowed between lines:
#     ## GAP-<nn>
#     Status: open | resolved
#     Question: <the question, one line>
#     Spec: <requirement id>        (resolved entries only, required there)
#
# Fails when a marker exists outside specs/, an entry is open, a resolved entry
# names a requirement id that does not occur in specs/, or GAPS.md is anything
# other than the format above (including duplicate ids and unknown statuses).
# A git read error stops the gate with exit status 2. git grep exits 1 both
# when nothing matches and when it could not read an object; anything it writes
# to standard error is therefore taken as a read error.
# The gate checks that an answer is referenced, not that it is right.
set -euo pipefail
export LC_ALL=C

die() { printf 'gap-gate: %s\n' "$*" >&2; exit 2; }

# Render untrusted text on one line: control bytes and backslashes become \xNN.
show() {
  local s=$1 out='' c i
  if [[ $s != *[[:cntrl:]\\]* ]]; then printf '%s' "$s"; return; fi
  for ((i = 0; i < ${#s}; i++)); do
    c=${s:i:1}
    case $c in
      [[:cntrl:]] | \\) printf -v c '\\x%02X' "'$c" ;;
    esac
    out+=$c
  done
  printf '%s' "$out"
}

[ "$#" -eq 1 ] || die "usage: gap-gate.sh <head>"
head_ref=$1
command -v iconv >/dev/null || die "iconv is required"

cd "$(git rev-parse --show-toplevel)"
head_sha=$(git rev-parse --verify --quiet "${head_ref}^{commit}") || die "cannot resolve head"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fail=0
# $1 is already safe to print (built from show() output and fixed text).
problem() {
  local s=$1
  s=${s//'%'/%25}; s=${s//$'\r'/%0D}; s=${s//$'\n'/%0A}
  printf 'finding: %s\n' "$1"
  printf '::error title=cleanroom gap::%s\n' "$s"
  fail=1
}

printf 'gap-gate: head %s\n' "$head_sha"

# 1. Markers outside specs/. With -z, git prints "<sha>:<path>\0<line>\0<match>\n".
markers="$work/markers"
set +e
git grep -z --text -n -w -E -o 'GAP-[0-9]+' "$head_sha" -- . ':(exclude)specs/' >"$markers" 2>"$work/grep-err"
rc=$?
set -e
if [ "$rc" -gt 1 ] || [ -s "$work/grep-err" ]; then
  die "git grep failed with status $rc: $(show "$(head -n 1 "$work/grep-err")")"
fi
name=''
while IFS= read -r -d '' name; do
  IFS= read -r -d '' lineno || die "cannot parse git grep output"
  IFS= read -r m || die "cannot parse git grep output"
  name=${name#"$head_sha":}
  problem "GAP marker outside specs/: $(show "$name"):$(show "$lineno"): $(show "$m")"
  name=''
done <"$markers"
[ -z "$name" ] || die "truncated output from git grep"

# 2. specs/GAPS.md: absent, not a regular file, unreadable, or parsed in full.
entry="$work/entry"
git ls-tree -z --full-tree "$head_sha" -- specs/GAPS.md >"$entry" || die "git ls-tree failed with status $?"
if [ ! -s "$entry" ]; then
  printf 'gap-gate: no specs/GAPS.md in the head tree\n'
else
  rec=$(tr '\0' '\n' <"$entry")
  [[ $rec =~ ^([0-7]{6})\ (blob|tree|commit)\ ([0-9a-f]{40}|[0-9a-f]{64})$'\t'specs/GAPS\.md$ ]] ||
    die "cannot parse git ls-tree output for specs/GAPS.md"
  gmode=${BASH_REMATCH[1]} gsha=${BASH_REMATCH[3]}
  case "$gmode" in
    100644 | 100755)
      blob="$work/gaps"
      git cat-file blob "$gsha" >"$blob" || die "cannot read specs/GAPS.md (git cat-file status $?)"
      if [ "$(tr -cd '\000' <"$blob" | wc -c)" -ne 0 ] || ! iconv -f UTF-8 -t UTF-8 <"$blob" >/dev/null 2>&1; then
        problem "specs/GAPS.md is not UTF-8 text without NUL bytes; the gate cannot read it"
      else
        parsed="$work/parsed"
        awk '
          function err(msg) { printf "ERR\t%d: %s\n", NR, msg }
          function flush() {
            if (id == "") return
            if (state == "heading") err(id ": no Status line after the heading")
            else if (state == "status") err(id ": no Question line after the Status line")
            else if (status == "resolved" && spec == "") err(id ": resolved without a Spec line")
            else if (status == "open") print "OPEN\t" id
            else if (status == "resolved") print "RESOLVED\t" id "\t" spec
            id = ""
          }
          BEGIN { id = ""; entries = 0 }
          { sub(/\r$/, ""); sub(/[ \t]+$/, "") }
          !entries && substr($0, 1, 3) != "## " && $0 != "##" {
            if (tolower($0) ~ /(^|[^a-z0-9_])gap-[0-9]/) err("gap id before the first entry heading")
            next
          }
          { entries = 1 }
          /^$/ { next }
          /^#/ {
            flush()
            if ($0 !~ /^## GAP-[0-9]+$/) { err("not an entry heading (expected \"## GAP-<digits>\")"); bad = 1; next }
            bad = 0
            id = substr($0, 4)
            n = substr(id, 5) + 0
            if (n in SEEN) { err("duplicate id " id " (same number as " SEEN[n] ")"); id = ""; bad = 1; next }
            SEEN[n] = id
            status = ""; spec = ""; state = "heading"
            next
          }
          bad { next }
          id == "" { err("line outside an entry"); next }
          state == "heading" {
            if ($0 !~ /^Status: /) { err(id ": expected a Status line"); id = ""; bad = 1; next }
            status = substr($0, 9)
            if (status != "open" && status != "resolved") { err(id ": unknown status (expected open or resolved)"); id = ""; bad = 1; next }
            state = "status"; next
          }
          state == "status" {
            if ($0 !~ /^Question: [^ \t]/) { err(id ": expected a Question line"); id = ""; bad = 1; next }
            state = "question"; next
          }
          state == "question" && status == "resolved" && /^Spec: / {
            spec = substr($0, 7)
            if (spec !~ /^[^ \t]+$/) { err(id ": Spec must name exactly one requirement id"); id = ""; bad = 1; next }
            state = "spec"; next
          }
          { err(id ": unexpected line (an entry is a heading, Status, Question and, when resolved, one Spec line)"); id = ""; bad = 1 }
          END { flush() }' "$blob" >"$parsed" || die "awk failed"
        open_count=0; resolved_count=0
        while IFS=$'\t' read -r kind a b; do
          case "$kind" in
            ERR) problem "specs/GAPS.md line $(show "$a")" ;;
            OPEN)
              open_count=$((open_count + 1))
              problem "specs/GAPS.md: $(show "$a") is open"
              ;;
            RESOLVED)
              resolved_count=$((resolved_count + 1))
              set +e
              git grep -q -F -w -e "$b" "$head_sha" -- specs ':(exclude)specs/GAPS.md' 2>"$work/grep-err"
              rc=$?
              set -e
              [ ! -s "$work/grep-err" ] || die "git grep failed with status $rc: $(show "$(head -n 1 "$work/grep-err")")"
              case "$rc" in
                0) ;;
                1) problem "specs/GAPS.md: $(show "$a") is resolved by '$(show "$b")', which does not occur in specs/" ;;
                *) die "git grep failed with status $rc" ;;
              esac
              ;;
            *) die "unexpected parser output" ;;
          esac
        done <"$parsed"
        printf 'gap-gate: specs/GAPS.md has %s open and %s resolved entries\n' "$open_count" "$resolved_count"
      fi
      ;;
    *)
      problem "specs/GAPS.md is not a regular file (mode $gmode); the gate cannot read it"
      ;;
  esac
fi

if [ "$fail" -ne 0 ]; then
  printf 'gap-gate: FAILED\n'
  exit 1
fi
printf 'gap-gate: passed\n'
