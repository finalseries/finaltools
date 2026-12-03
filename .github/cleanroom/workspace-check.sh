#!/usr/bin/env bash
# cleanroom-ai Rust pack: prove that cargo-deny sees every manifest.
#
# Usage: workspace-check.sh <dir>
#
# Run after prepare-tree.sh, on the tree it prepared. Asks cargo for the
# workspace at <dir>/<cargo root>/Cargo.toml (cargo metadata --no-deps
# --offline, which resolves no dependency and runs no build script) and fails
# when:
#   - the workspace root cargo reports is not <dir>/<cargo root>;
#   - a Cargo.toml tracked in the tree is neither the root manifest nor the
#     manifest of a workspace member, so its dependencies would not be checked;
#   - a member, or a path dependency of a member, lies outside <dir>;
#   - cargo cannot read the workspace.
# <cargo root> is $CLEANROOM_CARGO_ROOT, default "." (the repository root).
# $CLEANROOM_RUST, when set, names the rustup toolchain to run (cargo
# +<toolchain>); the workflow sets it to the version cargo-deny runs with, so
# both read the manifests with the same cargo. The version is printed.
# Needs cargo and jq. Exit status: 0 passed, 1 findings, 2 usage or tool error.
set -euo pipefail
export LC_ALL=C

die() { printf 'workspace-check: %s\n' "$*" >&2; exit 2; }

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

[ "$#" -eq 1 ] || die "usage: workspace-check.sh <dir>"
dir=$1
command -v cargo >/dev/null || die "cargo is required"
cargo=(cargo)
if [ -n "${CLEANROOM_RUST-}" ]; then
  [[ $CLEANROOM_RUST =~ ^[0-9A-Za-z][0-9A-Za-z._-]*$ ]] || die "CLEANROOM_RUST is not a toolchain name"
  cargo+=("+$CLEANROOM_RUST")
fi
command -v jq >/dev/null || die "jq is required"

root=${CLEANROOM_CARGO_ROOT:-.}
root=${root#./}
root=${root%/}
[ -n "$root" ] || root=.
case "$root" in
  /* | .. | ../* | */.. | */../*) die "CLEANROOM_CARGO_ROOT must be a relative path inside the repository" ;;
esac

cd "$(git rev-parse --show-toplevel)"
[ -d "$dir" ] || die "$dir is not a directory; run prepare-tree.sh first"
leftover=$(find "$dir" -path "$dir/.git" -prune -o \
  \( -name .cargo -o -name rust-toolchain -o -name rust-toolchain.toml -o -name deny.toml \) -print)
[ -z "$leftover" ] || die "tool configuration is still in $dir; run prepare-tree.sh first"

top=$(cd "$dir" && pwd -P)
# Git for Windows: give cargo and jq the same mixed-style path cargo prints.
if command -v cygpath >/dev/null; then top=$(cygpath -m "$top"); fi
if [ "$root" = . ]; then ws="$top"; else ws="$top/$root"; fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Every tracked Cargo.toml, as an absolute path, NUL-separated.
list="$work/list"
git -C "$dir" ls-tree -r -z --full-tree --name-only HEAD >"$list" || die "git ls-tree failed with status $?"
manifests="$work/manifests"
: >"$manifests"
count=0
p=''
while IFS= read -r -d '' p; do
  case "${p##*/}" in Cargo.toml) printf '%s/%s\0' "$top" "$p" >>"$manifests"; count=$((count + 1)) ;; esac
  p=''
done <"$list"
[ -z "$p" ] || die "truncated output from git ls-tree"
[ -f "$ws/Cargo.toml" ] || {
  printf 'finding: [workspace] no Cargo.toml at the cargo root %s\n' "$(show "$root")"
  printf '::error title=cleanroom workspace::no Cargo.toml at the cargo root\n'
  exit 1
}

version=$("${cargo[@]}" --version) || die "cannot run ${cargo[*]}"
printf 'workspace-check: %s
' "$version"
meta="$work/metadata.json"
if ! "${cargo[@]}" metadata --format-version 1 --no-deps --offline --manifest-path "$ws/Cargo.toml" >"$meta" 2>"$work/err"; then
  printf 'workspace-check: cargo metadata failed on the pull request tree:\n'
  while IFS= read -r l || [ -n "$l" ]; do printf '  | %s\n' "$(show "$l")"; done <"$work/err"
  printf '::error title=cleanroom workspace::cargo could not read the workspace; see the job log\n'
  exit 1
fi

out="$work/findings"
jq -r --rawfile tree "$manifests" --arg top "$top" --arg ws "$ws" '
  def n: gsub("\\\\"; "/");
  def rel: if startswith($top + "/") then .[($top | length) + 1:] else . end;
  .workspace_members as $ids
  | [.packages[] | select(.id as $i | any($ids[]; . == $i))] as $members
  | ($members | map(.manifest_path | n)) as $mpaths
  | ($tree | split("\u0000") | map(select(length > 0))) as $all
  | (.workspace_root | n) as $root
  | ( (if $root != $ws then "workspace-root\tcargo reports the workspace root \($root | rel | tojson), not the cargo root" else empty end),
      ($all[] | select(. != $ws + "/Cargo.toml") | select(. as $p | any($mpaths[]; . == $p) | not)
        | "workspace-member\t\(rel | tojson) is not a member of the checked workspace; its dependencies would not be checked"),
      ($mpaths[] | select(startswith($top + "/") | not)
        | "workspace-member\tmember manifest \(tojson) is outside the pull request tree"),
      ($members[] | .dependencies[]? | select(.path != null) | (.path | n) | select(startswith($top + "/") | not)
        | "path-dependency\tpath dependency \(tojson) is outside the pull request tree") )
' "$meta" >"$out" || die "jq failed"

members=$(jq '.workspace_members | length' "$meta" | tr -d '\r') || die "jq failed"
printf 'workspace-check: %s Cargo.toml file(s) in the tree, %s workspace member(s) under %s\n' "$count" "$members" "$(show "$root")"
if [ ! -s "$out" ]; then
  printf 'workspace-check: passed\n'
  exit 0
fi
printf 'workspace-check: FAILED\n'
while IFS=$'\t' read -r rule msg; do
  msg=${msg%$'\r'}
  printf 'finding: [%s] %s\n' "$rule" "$(show "$msg")"
  m=$(show "$msg"); m=${m//'%'/%25}
  printf '::error title=cleanroom %s::%s\n' "$rule" "$m"
done <"$out"
exit 1
