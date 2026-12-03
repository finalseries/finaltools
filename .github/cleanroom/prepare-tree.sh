#!/usr/bin/env bash
# cleanroom-ai Rust pack: materialise the pull request tree for cargo.
#
# Usage: prepare-tree.sh <head> <dir>
#
# 1. Reads the raw git tree of <head> and rejects every symlink and every
#    gitlink (submodule) in it, unless policy.txt next to this script allows
#    that path with an "allow-symlink <path>" or "allow-gitlink <path>" line.
#    This happens before anything is written to disk.
# 2. Creates a detached worktree of <head> at <dir>. An allowed symlink must
#    resolve to a path inside <dir>.
# 3. Deletes from the worktree every .cargo entry, every rust-toolchain and
#    rust-toolchain.toml, and every deny.toml, whatever their type. cargo then
#    runs with the base commit's configuration only. A pull request that
#    changes those files is not rejected here; code-owner review holds it.
#
# Exit status: 0 ready, 1 the tree was rejected, 2 usage or git error.
set -euo pipefail
export LC_ALL=C

die() { printf 'prepare-tree: %s\n' "$*" >&2; exit 2; }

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

[ "$#" -eq 2 ] || die "usage: prepare-tree.sh <head> <dir>"
head_ref=$1
dir=$2

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
policy="$here/policy.txt"
[ -f "$policy" ] || die "policy file not found next to the script"

cd "$(git rev-parse --show-toplevel)"
head_sha=$(git rev-parse --verify --quiet "${head_ref}^{commit}") || die "cannot resolve head"
[ ! -e "$dir" ] || die "$dir already exists"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

allowed_links="$work/allow-symlink"; allowed_gitlinks="$work/allow-gitlink"
: >"$allowed_links"; : >"$allowed_gitlinks"
while IFS= read -r raw || [ -n "$raw" ]; do
  line=${raw%$'\r'}
  line="${line#"${line%%[![:space:]]*}"}"
  case "$line" in '' | '#'*) continue ;; esac
  key=${line%%[[:space:]]*}
  value=${line#"$key"}
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  case "$key" in
    allow-symlink) printf '%s\n' "$value" >>"$allowed_links" ;;
    allow-gitlink) printf '%s\n' "$value" >>"$allowed_gitlinks" ;;
  esac
done <"$policy"
listed() { local p=$1 e; while IFS= read -r e; do [ "$p" = "$e" ] && return 0; done <"$2"; return 1; }

# 1. Symlinks and gitlinks, from the raw tree, before anything is checked out.
tree="$work/tree"
git ls-tree -r -z --full-tree "$head_sha" >"$tree" || die "git ls-tree failed with status $?"
rejected=0
links="$work/links"
: >"$links"
rec=''
while IFS= read -r -d '' rec; do
  [[ $rec == *$'\t'* ]] || die "cannot parse git ls-tree entry"
  meta=${rec%%$'\t'*}
  path=${rec#*$'\t'}
  rec=''
  [[ $meta =~ ^([0-7]{6})\ (blob|commit)\ ([0-9a-f]{40}|[0-9a-f]{64})$ ]] || die "cannot parse git ls-tree entry: $(show "$meta")"
  case "${BASH_REMATCH[1]}" in
    120000)
      if listed "$path" "$allowed_links"; then
        printf '%s\0' "$path" >>"$links"
      else
        printf 'prepare-tree: rejected: symlink in the pull request tree: %s\n' "$(show "$path")"
        rejected=1
      fi
      ;;
    160000)
      if ! listed "$path" "$allowed_gitlinks"; then
        printf 'prepare-tree: rejected: gitlink (submodule) in the pull request tree: %s\n' "$(show "$path")"
        rejected=1
      fi
      ;;
  esac
done <"$tree"
[ -z "$rec" ] || die "truncated output from git ls-tree"
if [ "$rejected" -ne 0 ]; then
  printf '::error title=cleanroom prepare-tree::symlinks or gitlinks in the pull request tree; see the job log. A code owner can allow a path in policy.txt.\n'
  exit 1
fi

# 2. The worktree.
git -c advice.detachedHead=false worktree add --detach "$dir" "$head_sha" >/dev/null ||
  die "git worktree add failed"
top=$(cd "$dir" && pwd -P)
while IFS= read -r -d '' path; do
  target=$(realpath -m -- "$top/$path") || die "realpath failed"
  case "$target" in
    "$top"/*) ;;
    *)
      printf 'prepare-tree: rejected: allowed symlink %s resolves outside the tree\n' "$(show "$path")"
      rejected=1
      ;;
  esac
done <"$links"
if [ "$rejected" -ne 0 ]; then
  printf '::error title=cleanroom prepare-tree::an allowed symlink resolves outside the pull request tree\n'
  exit 1
fi

# 3. Tool configuration.
neutralise() {
  find "$dir" -path "$dir/.git" -prune -o \
    \( -name .cargo -o -name rust-toolchain -o -name rust-toolchain.toml -o -name deny.toml \) "$@"
}

removed=$(neutralise -prune -print)
if [ -n "$removed" ]; then
  printf 'prepare-tree: removing tool configuration from the pull request tree:\n'
  neutralise -prune -print0 | while IFS= read -r -d '' p; do printf '  removed: %s\n' "$(show "$p")"; done
  neutralise -prune -exec rm -rf -- {} +
else
  printf 'prepare-tree: no .cargo, rust-toolchain or deny.toml entries in the pull request tree\n'
fi

left=$(neutralise -prune -print)
[ -z "$left" ] || die "could not remove: $(show "$left")"
printf 'prepare-tree: %s is ready at %s\n' "$(git -C "$dir" rev-parse HEAD)" "$(show "$dir")"
