#!/usr/bin/env bash
# cleanroom-ai: bind a gate job to the trusted workflow commit and the event's head.
#
# Usage: fetch-pr.sh <pr-number> <base-sha> <head-sha> [<depth>]
#
# <base-sha> is the commit the workflow itself came from (github.workflow_sha,
# the tip of the default branch when the event fired); <head-sha> is the
# event's pull request head. Run from the checkout of <base-sha>, before any
# gate script.
#   - Fails unless the checked-out commit is exactly <base-sha>, so the gate
#     scripts and policy come from the same commit as the workflow.
#   - Fetches refs/pull/<pr-number>/head into refs/remotes/pr/head (with
#     --depth=<depth> when given) and fails unless it is exactly <head-sha>.
#     When the pull request moved after the event, this run fails; the run
#     for the newer commit checks that commit.
#   - Without <depth>: fails unless <base-sha> is an ancestor of <head-sha>,
#     that is, unless the pull request contains the base it is checked
#     against. With <depth> the history is shallow and this is not checked;
#     the job that runs without <depth> checks it.
# Extra git configuration for the fetch (a one-shot credential) can be passed
# with GIT_CONFIG_COUNT, GIT_CONFIG_KEY_<n> and GIT_CONFIG_VALUE_<n>.
# Exit status: 0 bound, 1 a commit does not match, 2 usage or git error.
set -euo pipefail
export LC_ALL=C

die() { printf 'fetch-pr: %s\n' "$*" >&2; exit 2; }
mismatch() { printf 'fetch-pr: %s\n' "$1"; printf '::error title=cleanroom fetch::%s\n' "$1"; exit 1; }

[ "$#" -eq 3 ] || [ "$#" -eq 4 ] || die "usage: fetch-pr.sh <pr-number> <base-sha> <head-sha> [<depth>]"
pr=$1 base=$2 head=$3 depth=${4-}
sha_re='^([0-9a-f]{40}|[0-9a-f]{64})$'
[[ $pr =~ ^[1-9][0-9]*$ ]] || die "pull request number must be a positive integer"
[[ $base =~ $sha_re ]] || die "base must be a full commit SHA"
[[ $head =~ $sha_re ]] || die "head must be a full commit SHA"
[ -z "$depth" ] || [[ $depth =~ ^[1-9][0-9]*$ ]] || die "depth must be a positive integer"

cd "$(git rev-parse --show-toplevel)"
checked=$(git rev-parse --verify --quiet 'HEAD^{commit}') || die "no commit is checked out"
[ "$checked" = "$base" ] ||
  mismatch "the checked-out commit $checked is not the base commit $base"

args=(fetch --no-tags --no-recurse-submodules)
[ -z "$depth" ] || args+=("--depth=$depth")
git "${args[@]}" origin "+refs/pull/$pr/head:refs/remotes/pr/head" || die "git fetch failed"
got=$(git rev-parse --verify --quiet 'refs/remotes/pr/head^{commit}') || die "the fetched ref is not a commit"
[ "$got" = "$head" ] ||
  mismatch "refs/pull/$pr/head is $got, not the event's head commit $head; the pull request changed after this run was triggered"

if [ -z "$depth" ]; then
  rc=0
  git merge-base --is-ancestor "$base" "$head" || rc=$?
  case "$rc" in
    0) ancestry="and contains the base" ;;
    1) mismatch "head $head does not contain the base commit $base; update the branch with the current base" ;;
    *) die "git merge-base --is-ancestor failed with status $rc" ;;
  esac
else
  ancestry="(shallow fetch: ancestry is checked by the job that fetches full history)"
fi
printf 'fetch-pr: base %s is checked out; head %s is fetched, matches the event %s\n' "$base" "$head" "$ancestry"
