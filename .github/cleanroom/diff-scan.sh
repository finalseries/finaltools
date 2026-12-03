#!/usr/bin/env bash
# cleanroom-ai diff gate.
#
# Usage: diff-scan.sh <base> <head>
#
# <base> and <head> are commits (the workflow passes the event's SHAs).
# Reads git objects only. Nothing from the pull request is checked out or run.
# Policy (allowed SPDX expressions, allowed holders, exceptions) comes from
# policy.txt next to this script, that is, from the base commit.
#
# Which files: every file the pull request adds or changes (merge base -> head,
# as listed by git). Each one is scanned whole, as it is at <head>, not only
# the lines the pull request touched. No patch text is read.
#
# Fails on, in each such file:
#   - an SPDX license tag whose value is not exactly one of the "spdx" lines of
#     policy.txt (see "SPDX tags" below);
#   - a copyright notice whose holder policy.txt does not allow (see
#     "Copyright notices" below);
#   - well-known license text, outside the license files policy.txt names;
#   - content that is not UTF-8 text without NUL bytes (the rules above could
#     not read it).
# Fails on new files under vendor/, third_party/ and similar directories.
# Fails on the head tree:
#   - a Cargo.lock other than <cargo root>/Cargo.lock;
#   - a Cargo.toml outside <cargo root>, or one that is not a regular file.
# <cargo root> is $CLEANROOM_CARGO_ROOT, default "." (the repository root).
# Whether each Cargo.toml belongs to the checked workspace is decided by cargo,
# in workspace-check.sh, not here.
#
# SPDX tags. A line holds a tag when it contains the word
# SPDX-License-Identifier (any letter case), then optional blanks, then a
# colon. The value is the rest of the line, with blanks at both ends removed
# and then at most one of these closers removed from its end, with the blanks
# before it:   */   (C-style comment)   -->   (HTML comment)   `   (Markdown
# inline code). One exception: when the tag stands inside a Markdown inline
# code span (an odd number of backticks before it on the line), the value ends
# at the next backtick, so a sentence may go on after the span. The value must
# then equal an "spdx" line of policy.txt byte for byte. Nothing else is
# parsed: a different letter case, other spacing, extra text or another closer
# fails. A file that must show other values (tests, documentation) is listed
# as exempt in policy.txt.
#
# How copyright notices are found. A line holds one when it has:
#   - SPDX-FileCopyrightText or SPDX-SnippetCopyrightText (any letter case),
#     optional blanks and a colon, anywhere on the line; or
#   - at its start, after blanks, comment markers (any run of / * # ; % !
#     and backticks, two or more -, <!--, {#, {-, (*) and HTML start tags
#     such as <footer>:
#     the word Copyright or COPYRIGHT (an s may follow) and then a blank, a
#     colon, (c), the copyright sign or a digit; or the copyright sign. No
#     year is needed. Not applied in the license files policy.txt names,
#     whose text uses the word in sentences; or
#   - anywhere on the line, in any letter case: copyright followed by (c),
#     the copyright sign or a digit; the copyright sign followed by a digit;
#     (c) followed by a four-digit year.
# When the notice stands inside a Markdown inline code span (an odd number of
# backticks before it on the line), it ends at the next backtick.
# The holder is the rest of the notice, with the marker, (c), the copyright
# sign, four-digit years, the separators - , : ; and a leading "by" removed
# from its front, and comment closers ( */ --> #} %} *) ), backticks, HTML
# end tags such as </footer>, "All rights reserved" and . , ; removed from its
# end. It must equal a "copyright" line of policy.txt (a run of blanks counts
# as one blank). Nothing else is read as a notice: REUSE.toml, .license files
# and DEP-5 files are scanned as ordinary text only.
#
# Exit status: 0 no findings; 1 findings, or no merge base between <base> and
# <head>; 2 a git command or another tool failed (the scan stops: fail closed).
set -euo pipefail
export LC_ALL=C

die() { printf 'diff-scan: %s\n' "$*" >&2; exit 2; }

# Render untrusted text (paths, excerpts) on one line: control bytes and
# backslashes become \xNN, so nothing from the pull request can start a new
# log line or a workflow command.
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

[ "$#" -eq 2 ] || die "usage: diff-scan.sh <base> <head>"
base_ref=$1
head_ref=$2

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
policy="$here/policy.txt"
[ -f "$policy" ] || die "policy file not found next to the script"
command -v iconv >/dev/null || die "iconv is required"

cd "$(git rev-parse --show-toplevel)"

base_sha=$(git rev-parse --verify --quiet "${base_ref}^{commit}") || die "cannot resolve base"
head_sha=$(git rev-parse --verify --quiet "${head_ref}^{commit}") || die "cannot resolve head"

# git merge-base exits 1 when the commits share no ancestor, and with another
# status when git itself fails.
mb_rc=0
mb=$(git merge-base "$base_sha" "$head_sha") || mb_rc=$?
case "$mb_rc" in
  0) ;;
  1) printf '::error::diff-scan: no merge base between base and head; refusing to scan\n'; exit 1 ;;
  *) die "git merge-base failed with status $mb_rc" ;;
esac

root=${CLEANROOM_CARGO_ROOT:-.}
root=${root#./}
root=${root%/}
[ -n "$root" ] || root=.
case "$root" in
  /* | .. | ../* | */.. | */../*) die "CLEANROOM_CARGO_ROOT must be a relative path inside the repository" ;;
esac
if [ "$root" = . ]; then prefix=""; else prefix="$root/"; fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Policy: "<key> <value>" lines; '#' starts a comment line. The value is the
# rest of the line with blanks at both ends removed.
spdx_file="$work/spdx"; holder_file="$work/holders"
licfile_file="$work/license-files"; exempt_file="$work/exempt"
: >"$spdx_file"; : >"$holder_file"; : >"$licfile_file"; : >"$exempt_file"
while IFS= read -r raw || [ -n "$raw" ]; do
  line=${raw%$'\r'}
  line="${line#"${line%%[![:space:]]*}"}"
  case "$line" in '' | '#'*) continue ;; esac
  key=${line%%[[:space:]]*}
  value=${line#"$key"}
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  [ -n "$value" ] || die "policy.txt: '$key' has no value"
  case "$key" in
    spdx) printf '%s\n' "$value" >>"$spdx_file" ;;
    copyright) printf '%s\n' "$value" >>"$holder_file" ;;
    license-file) printf '%s\n' "$value" >>"$licfile_file" ;;
    exempt) printf '%s\n' "$value" >>"$exempt_file" ;;
    allow-symlink | allow-gitlink) ;; # read by prepare-tree.sh
    *) die "policy.txt: unknown key '$key'" ;;
  esac
done <"$policy"

# Annotation helpers: escape values per the GitHub workflow command format.
esc_data() { local s=$1; s=${s//'%'/%25}; s=${s//$'\r'/%0D}; s=${s//$'\n'/%0A}; printf '%s' "$s"; }
esc_prop() { local s; s=$(esc_data "$1"); s=${s//:/%3A}; s=${s//,/%2C}; printf '%s' "$s"; }

is_exempt() {
  local p=$1 e
  while IFS= read -r e; do
    case "$e" in
      */) case "$p" in "$e"*) return 0 ;; esac ;;
      *) [ "$p" = "$e" ] && return 0 ;;
    esac
  done <"$exempt_file"
  return 1
}
is_license_file() {
  local p=$1 e
  while IFS= read -r e; do [ "$p" = "$e" ] && return 0; done <"$licfile_file"
  return 1
}

# Findings: one line per finding, fields separated by tabs. Every field is
# rendered with show(), so none holds a tab or a newline.
findings="$work/findings"
: >"$findings"
finding() { printf '%s\t%s\t%s\t%s\n' "$(show "$1")" "$2" "$3" "$(show "$4")" >>"$findings"; }

# Run git with its output in a file. A non-zero status is a read error.
git_to() {
  local out=$1
  shift
  git "$@" >"$out" || die "git $1 failed with status $?"
}

# Exit 0 when the file is UTF-8 text without NUL bytes.
is_utf8_text() {
  [ "$(tr -cd '\000' <"$1" | wc -c)" -eq 0 ] || return 1
  iconv -f UTF-8 -t UTF-8 <"$1" >/dev/null 2>&1
}

# Text rules over every line of one file. Output: one
# "<line>\t<rule>\t<message>" line per finding.
# shellcheck disable=SC2016 # awk program
rules_awk='
function trim(s) { sub(/^[ \t]+/, "", s); sub(/[ \t]+$/, "", s); return s }
function report(n, rule, msg) { printf "%d\t%s\t%s\n", n, rule, msg }
function cut(s) { return length(s) > 160 ? substr(s, 1, 160) "..." : s }
function check_spdx(n, line,   value, before, i) {
  if (!match(tolower(line), /spdx-license-identifier[ \t]*:/)) return
  value = substr(line, RSTART + RLENGTH)
  # Inside a Markdown code span (an odd number of backticks before the tag),
  # the value ends at the next backtick.
  before = substr(line, 1, RSTART - 1)
  if (gsub(/`/, "", before) % 2 == 1 && (i = index(value, "`")) > 0) value = substr(value, 1, i - 1)
  value = trim(value)
  # The closers removed from the end of the value: */ --> and a backtick.
  sub(/[ \t]*(\*\/|-->|`)$/, "", value)
  if (value in SPDX) return
  if (value == "") report(n, "spdx", "SPDX license tag without a value")
  else report(n, "spdx", "SPDX license tag value is not exactly an expression policy.txt allows: \"" cut(value) "\"")
}
function check_copyright(n, line,   lc, s, prev, holder, at, before, i) {
  sub(/[ \t]+$/, "", line)
  lc = tolower(line)
  if (match(lc, /spdx-(file|snippet)copyrighttext[ \t]*:/)) {
    at = RSTART
    s = substr(line, RSTART + RLENGTH)
  } else if (!licfile && match(line, LEAD) && substr(line, RLENGTH + 1) ~ /^((Copyright|COPYRIGHT)[sS]?([ \t:]|\([cC]\)|\302\251|[0-9])|\302\251)/) {
    # A notice at the start of the line; the year may be left out.
    at = RLENGTH + 1
    s = substr(line, at)
  } else if (match(lc, /copyright[ \t]*(\(c\)|\302\251|[0-9])/) || match(lc, /\302\251[ \t]*[0-9]/) || match(lc, /\(c\)[ \t]*[0-9][0-9][0-9][0-9]/)) {
    at = RSTART
    s = substr(line, RSTART)
  } else {
    return
  }
  # Inside a Markdown code span (an odd number of backticks before the
  # notice), the notice ends at the next backtick.
  before = substr(line, 1, at - 1)
  if (gsub(/`/, "", before) % 2 == 1 && (i = index(s, "`")) > 0) s = substr(s, 1, i - 1)
  # Strip the marker, years and separators from the front.
  prev = ""
  while (s != prev) {
    prev = s
    sub(/^[ \t]+/, "", s)
    sub(/^[Cc][Oo][Pp][Yy][Rr][Ii][Gg][Hh][Tt][Ss]?/, "", s)
    sub(/^\([Cc]\)/, "", s)
    sub(/^\302\251/, "", s)
    sub(/^[0-9][0-9][0-9][0-9]/, "", s)
    sub(/^[-,:;]/, "", s)
  }
  sub(/^[Bb][Yy][ \t]+/, "", s)
  # Strip comment closers, backticks, HTML end tags and boilerplate from the end.
  prev = ""
  while (s != prev) {
    prev = s
    s = trim(s)
    sub(/(\*\/|-->|#\}|%\}|\*\)|`|<\/[A-Za-z][A-Za-z0-9]*>)$/, "", s)
    sub(/[Aa]ll [Rr]ights [Rr]eserved\.?$/, "", s)
    sub(/[.,;]$/, "", s)
  }
  holder = trim(s)
  gsub(/[ \t]+/, " ", holder)
  if (holder == "") report(n, "copyright", "copyright line without a holder")
  else if (!(holder in HOLDER)) report(n, "copyright", "copyright holder not allowed by policy.txt: " cut(holder))
}
function check_license_text(n, line,   lc, i) {
  lc = tolower(line)
  for (i = 1; i <= NPH; i++) {
    if (match(lc, PH[i])) { report(n, "license-text", "well-known license text outside the license files: \"" cut(substr(line, RSTART, RLENGTH)) "\""); return }
  }
}
BEGIN {
  # Blanks, comment markers and HTML start tags at the start of a line.
  LEAD = "^[ \t]*(([/*#;%!`]+|--+|<!--|[{][#-]|[(][*]|<[A-Za-z][^<>]*>)[ \t]*)*"
  while ((getline l < spdx_file) > 0) SPDX[l] = 1
  while ((getline l < holder_file) > 0) { gsub(/[ \t]+/, " ", l); HOLDER[l] = 1 }
  # Distinctive phrases of common license texts and headers, lowercase.
  # Bracketed letters keep this script from matching its own source.
  NPH = 0
  PH[++NPH] = "^[^a-z]*gnu (lesser |library |affero )?general public licen[s]e[^a-z]*$"
  PH[++NPH] = "terms of the gnu (lesser |library |affero )?general public licen[s]e"
  PH[++NPH] = "this program is free software[;:,]? you can redistribute it"
  PH[++NPH] = "permi[s]sion is hereby granted, free of charge, to any person"
  PH[++NPH] = "the software is provided \"as is\", without warranty of any kind"
  PH[++NPH] = "licensed under the apache licen[s]e, version 2"
  PH[++NPH] = "terms and conditions for use, reproduction,? and distribution"
  PH[++NPH] = "redistribution and use in source and binary form[s], with or without"
  PH[++NPH] = "permission to use, copy, modify,? and(/or)? distribute this software"
  PH[++NPH] = "this is free and unencumbered software released into the public domai[n]"
  PH[++NPH] = "subject to the terms of the mozilla public licen[s]e"
  PH[++NPH] = "^[^a-z]*mozilla public licen[s]e,? version 2\\.0[^a-z]*$"
  PH[++NPH] = "^[^a-z]*eclipse public licen[s]e - v ?[0-9]"
  PH[++NPH] = "^[^a-z]*boost software licen[s]e - version 1\\.0"
  PH[++NPH] = "common development and distribution licen[s]e"
  PH[++NPH] = "european union public licen[s]e"
  PH[++NPH] = "creative commons corporation (\\(\"creative commons\"\\) )?is not a law firm"
}
{
  line = $0
  sub(/\r$/, "", line)
  check_spdx(NR, line)
  check_copyright(NR, line)
  if (!licfile) check_license_text(NR, line)
}'

# Scan one file whole, as stored in blob $2.
scan_file() {
  local path=$1 sha=$2 src="$work/content" lic=0 out="$work/rules" n rule msg
  git_to "$src" cat-file blob "$sha"
  if ! is_utf8_text "$src"; then
    finding "$path" 0 encoding "file is not UTF-8 text without NUL bytes; the gate cannot read it (list the file as exempt in policy.txt if it must be added)"
    return 0
  fi
  is_license_file "$path" && lic=1
  awk -v licfile="$lic" -v spdx_file="$spdx_file" -v holder_file="$holder_file" \
    "$rules_awk" "$src" >"$out" || die "awk failed on $(show "$path")"
  while IFS=$'\t' read -r n rule msg; do
    finding "$path" "$n" "$rule" "$msg"
  done <"$out"
}

printf 'diff-scan: base %s, merge base %s, head %s, cargo root %s\n' "$base_sha" "$mb" "$head_sha" "$(show "$root")"

# 1. Files the pull request adds or changes, NUL-separated, read only after
#    git succeeded. Each record: ":<old mode> <new mode> <old sha> <new sha>
#    <status>" then the path.
raw="$work/raw"
git_to "$raw" diff --raw -z --no-abbrev --no-renames "$mb" "$head_sha"
printf 'diff-scan: files the pull request adds or changes, each scanned whole at head:\n'
meta=''
while IFS= read -r -d '' meta; do
  IFS= read -r -d '' path || die "truncated output from git diff --raw"
  if [[ ! $meta =~ ^:([0-7]{6})\ ([0-7]{6})\ ([0-9a-f]{40}|[0-9a-f]{64})\ ([0-9a-f]{40}|[0-9a-f]{64})\ ([AMDT])$ ]]; then
    die "cannot parse git diff --raw entry: $(show "$meta")"
  fi
  nmode=${BASH_REMATCH[2]} nsha=${BASH_REMATCH[4]} status=${BASH_REMATCH[5]}
  meta=''
  [ "$status" != D ] || continue
  if is_exempt "$path"; then
    printf '  %s %s (exempt)\n' "$status" "$(show "$path")"
    continue
  fi
  printf '  %s %s\n' "$status" "$(show "$path")"
  if [ "$status" = A ]; then
    lower=${path,,}
    if [[ $lower =~ (^|/)(vendor|vendored|third[_-]?party|3rd[_-]?party)/ ]]; then
      finding "$path" 0 vendored-path "new file under a vendored-code directory"
    fi
  fi
  case "$nmode" in
    100[0-7][0-7][0-7] | 120000) scan_file "$path" "$nsha" ;;
    160000) ;; # a gitlink has no content here; prepare-tree.sh rejects it
    *) die "unexpected mode $nmode in git diff --raw" ;;
  esac
done <"$raw"
[ -z "$meta" ] || die "truncated output from git diff --raw"

# 2. Cargo layout of the head tree, by path and mode only.
tree="$work/tree"
git_to "$tree" ls-tree -r -z --full-tree "$head_sha"
rec=''
while IFS= read -r -d '' rec; do
  [[ $rec == *$'\t'* ]] || die "cannot parse git ls-tree entry"
  emeta=${rec%%$'\t'*}
  path=${rec#*$'\t'}
  rec=''
  [[ $emeta =~ ^([0-7]{6})\ (blob|commit)\ ([0-9a-f]{40}|[0-9a-f]{64})$ ]] || die "cannot parse git ls-tree entry: $(show "$emeta")"
  emode=${BASH_REMATCH[1]}
  case "${path##*/}" in
    Cargo.lock)
      is_exempt "$path" && continue
      if [ "$path" != "${prefix}Cargo.lock" ]; then
        finding "$path" 0 cargo-layout "Cargo.lock outside the cargo root ($root); only ${prefix}Cargo.lock is checked"
      fi
      ;;
    Cargo.toml)
      is_exempt "$path" && continue
      case "$path" in
        "$prefix"*) ;;
        *) finding "$path" 0 cargo-layout "Cargo.toml outside the cargo root ($root); its dependencies would not be checked"; continue ;;
      esac
      case "$emode" in
        100[0-7][0-7][0-7]) ;;
        *) finding "$path" 0 cargo-layout "Cargo.toml is not a regular file (mode $emode)" ;;
      esac
      ;;
  esac
done <"$tree"
[ -z "$rec" ] || die "truncated output from git ls-tree"

if [ ! -s "$findings" ]; then
  printf 'diff-scan: passed, no findings\n'
  exit 0
fi

count=$(wc -l <"$findings" | tr -d ' ')
printf 'diff-scan: FAILED with %s finding(s):\n' "$count"
while IFS=$'\t' read -r f n rule msg; do
  printf 'finding: [%s] %s:%s: %s\n' "$rule" "$f" "$n" "$msg"
  if [ "$n" -gt 0 ]; then
    printf '::error file=%s,line=%s,title=%s::%s\n' "$(esc_prop "$f")" "$n" "$(esc_prop "cleanroom $rule")" "$(esc_data "$msg")"
  else
    printf '::error file=%s,title=%s::%s\n' "$(esc_prop "$f")" "$(esc_prop "cleanroom $rule")" "$(esc_data "$msg")"
  fi
done <"$findings"
exit 1
