#!/usr/bin/env bash
# Prints `missing` if GitHub has no tag $1, or `present` if it has one on the
# commit of this run. Fails if the tag is on another commit.
# Needs GH_TOKEN, GH_REPO and GITHUB_SHA.
set -euo pipefail

tag="$1"
# All tags that start with this name, as [] and not an error if there is none.
found="$(gh api "repos/$GH_REPO/git/matching-refs/tags/$tag" \
  --jq ".[] | select(.ref == \"refs/tags/$tag\") | .ref")"
if [ -z "$found" ]; then
  echo missing
  exit
fi
# The commit, also of an annotated tag.
commit="$(gh api "repos/$GH_REPO/commits/tags/$tag" --jq .sha)"
if [ "$commit" != "$GITHUB_SHA" ]; then
  echo "Tag $tag sudah ada di commit lain ($commit). Naikkan version di Cargo.toml untuk rilis baru." >&2
  exit 1
fi
echo present
